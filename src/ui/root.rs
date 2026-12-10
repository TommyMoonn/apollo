//! GPUI application root and foreground worker settlement.

mod operation_defaults;
mod settings_view;
mod shortcut_editor;
mod theme_gallery;

use settings_view::SettingsPage;
use shortcut_editor::ShortcutEdit;

use std::{
    borrow::Cow,
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    path::PathBuf,
    process::ExitCode,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    App, Bounds, Context, ExternalPaths, FocusHandle, Subscription, Task, TextRenderingMode,
    TitlebarOptions, Window, WindowAppearance, WindowBackgroundAppearance, WindowBounds,
    WindowOptions, div, prelude::*, px, rgba, size,
};

use crate::app::{
    Application, NavigationState, Operation, QueueAction, background,
    discovery::MediaToolsState,
    queue::{QueueConfirmation, QueueEffect, QueueRemoval, WaitingTarget, entries::QueueEntryId},
};
use crate::media::container::MediaContainer;
use crate::progress_wake::MediaProgressWakeOwner;
use crate::queue::JobId;
use crate::settings::shortcuts::Command;
use crate::{
    app::dialogs::{
        DialogOutcome, DialogTarget, ExternalDrop, FileDialogCompletion, FileDialogRequest,
        InputDialogOrigin,
    },
    file_dialog::{FileDialogOwner, FileDialogStartError},
    native::{self, WindowOwner},
    settings::{self, AppSettings, ReduceMotion, ThemePreference, window::RememberedWindow},
};

use super::{
    MINIMUM_CONTENT_DIMENSIONS, batch,
    components::{self, ActionState, Button, ConfirmationModal, ProgressState, Tone},
    design::{FONT_FAMILY, METRICS as M, Palette, TextRole, WORDMARK_FAMILY, radius_px, ui_px},
    file_intake,
    motion::SmoothScroll,
    queue::{self, FinishedAction, WaitingAction, WaitingControls},
    shell, title_bar,
    typeface_picker::{FamilySelected, TypefacePicker},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum ExitState {
    Open,
    Confirming,
    Settling,
    Failed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BulkEditConfirmation {
    Discard,
    ReplaceOverrides,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LandingContent {
    ToolsUnavailable,
    Inspecting,
    Ready,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WorkspaceContent {
    Inspecting,
    Failed,
    Unavailable,
    ToolsUnavailable,
    Ready,
}

/// Only visible presentation changes trigger a new entrance. Return-origin
/// revisions and background progress do not change the visible page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SurfaceKey {
    Landing(LandingContent, bool),
    Operation(Operation, WorkspaceContent),
    Queue,
    Settings,
    QueueEdit,
    BatchSetup,
    BatchEdit,
}

impl SurfaceKey {
    fn current(core: &Application) -> Self {
        match core.navigation() {
            NavigationState::NoSource => {
                Self::Landing(landing_content(core), core.source.error().is_some())
            }
            NavigationState::SourceWorkspace { active_operation } => {
                let content = if core.source_workspace_is_inspecting() {
                    WorkspaceContent::Inspecting
                } else if core.source_workspace_error().is_some() {
                    WorkspaceContent::Failed
                } else if core.source_workspace_media().is_none() {
                    WorkspaceContent::Unavailable
                } else if core.discovery.ready().is_none() {
                    WorkspaceContent::ToolsUnavailable
                } else {
                    WorkspaceContent::Ready
                };
                Self::Operation(active_operation, content)
            }
            NavigationState::Queue { .. } => Self::Queue,
            NavigationState::Settings { .. } => Self::Settings,
            NavigationState::QueueEdit { .. } => Self::QueueEdit,
            NavigationState::BatchSetup => Self::BatchSetup,
            NavigationState::BatchEdit => Self::BatchEdit,
        }
    }
}

fn landing_content(core: &Application) -> LandingContent {
    if core.source.is_inspecting() {
        return LandingContent::Inspecting;
    }
    match core.discovery.state() {
        MediaToolsState::Unavailable(_) => LandingContent::ToolsUnavailable,
        MediaToolsState::Ready(_) => LandingContent::Ready,
    }
}

/// The active job owns progress through cancellation settlement, even after the queue is stopped.
fn queue_progress_state(
    run_state: crate::queue::QueueRunState,
    active: bool,
    cancelling: bool,
    fraction: Option<f32>,
) -> ProgressState<'static> {
    if active || cancelling {
        ProgressState::Active {
            label: if cancelling {
                "Cancelling queue job"
            } else if fraction.is_some_and(|value| value.is_finite() && value >= 1.) {
                "Finalizing queue job"
            } else {
                "Processing queue"
            },
            fraction: queue::unsettled_fraction(fraction),
        }
    } else if run_state != crate::queue::QueueRunState::Stopped {
        ProgressState::Waiting("Waiting to process queue")
    } else {
        ProgressState::Idle
    }
}

const FRAME_FORMATS: [crate::frame_capture::model::FrameCaptureFormat; 2] = [
    crate::frame_capture::model::FrameCaptureFormat::Png,
    crate::frame_capture::model::FrameCaptureFormat::Jpeg,
];

const REMUX_FORMATS: [MediaContainer; 2] = [MediaContainer::Mp4, MediaContainer::Matroska];

struct OutputControls {
    operation: Operation,
    session: u64,
    input: gpui::Entity<super::text_input::TextInput>,
    _subscription: gpui::Subscription,
    _observation: gpui::Subscription,
}

struct FormatControl {
    session: u64,
    operation: Operation,
    input: gpui::Entity<super::dropdown::Dropdown>,
    _subscription: gpui::Subscription,
}
struct SharedTimestampControl {
    session: u64,
    input: gpui::Entity<super::text_input::TextInput>,
    _subscription: gpui::Subscription,
    _observation: gpui::Subscription,
}
struct MixerTrackControl {
    presentation: super::audio_mix::TrackPresentation,
    metadata: String,
    gain: gpui::Entity<super::text_input::TextInput>,
    _subscription: gpui::Subscription,
}
struct MixerControls {
    session: u64,
    tracks: Vec<MixerTrackControl>,
    shared_gain: Option<(
        gpui::Entity<super::text_input::TextInput>,
        gpui::Subscription,
    )>,
    targets: Vec<(
        gpui::Entity<super::text_input::TextInput>,
        gpui::Subscription,
    )>,
}
struct UpscaleControls {
    session: u64,
    values: [String; 2],
    inputs: [gpui::Entity<super::text_input::TextInput>; 2],
    _subscriptions: [gpui::Subscription; 2],
    _observations: [gpui::Subscription; 2],
}
struct UpscaleEncodingControls {
    session: u64,
    codec: gpui::Entity<super::dropdown::Dropdown>,
    encoder: gpui::Entity<super::dropdown::Dropdown>,
    _subscriptions: [gpui::Subscription; 2],
}
struct UpscaleQualityControl {
    session: u64,
    codec: crate::upscale::model::VideoCodec,
    backend: crate::upscale::model::VideoEncoderBackend,
    value: String,
    input: gpui::Entity<super::text_input::TextInput>,
    _subscription: gpui::Subscription,
    _observation: gpui::Subscription,
}
struct FramePositionControls {
    session: u64,
    input: gpui::Entity<super::text_input::TextInput>,
    scrubber: gpui::Entity<super::frame_position::Scrubber>,
    step: gpui::Entity<super::dropdown::Dropdown>,
    custom_step: gpui::Entity<super::text_input::TextInput>,
    custom_text: String,
    _subscriptions: [gpui::Subscription; 7],
}
type ShortcutAction = Rc<dyn Fn(&mut ApolloRoot, &mut Window, &mut Context<ApolloRoot>)>;

struct ApolloRoot {
    core: Application,
    // Registered by the same enabled controls that render each frame.
    shortcut_actions: RefCell<HashMap<Command, ShortcutAction>>,
    shortcut_edit: Option<ShortcutEdit>,
    shortcut_space_down: bool,
    shortcut_focus: HashMap<Command, FocusHandle>,
    entrance: super::design::SurfaceEntrance<SurfaceKey>,
    focus: FocusHandle,
    whole_page_scroll: Rc<Cell<bool>>,
    dialog_focus: FocusHandle,
    retry_focus: FocusHandle,
    previous_focus: Option<FocusHandle>,
    queue_confirmation: Option<(QueueConfirmation, String)>,
    active_cancel_focus: FocusHandle,
    clear_finished_focus: FocusHandle,
    queue_removal: Option<(QueueRemoval, String, Option<usize>)>,
    bulk_edit_confirmation: Option<BulkEditConfirmation>,
    queue_cancel_focus: FocusHandle,
    queue_back_focus: FocusHandle,
    batch_add_focus: FocusHandle,
    waiting_focus: HashMap<(JobId, WaitingAction), FocusHandle>,
    finished_focus: HashMap<(JobId, FinishedAction), FocusHandle>,
    pending_entry_focus: HashMap<(QueueEntryId, WaitingAction), FocusHandle>,
    expanded_failure: Option<JobId>,
    finished_error: Option<(JobId, String)>,
    open_focus: FocusHandle,
    picker_focus: Option<FocusHandle>,
    external_drop: ExternalDrop,
    output_controls: Option<OutputControls>,
    format_control: Option<FormatControl>,
    shared_timestamp: Option<SharedTimestampControl>,
    pending_batch_operation: Option<Operation>,
    confirmation_modal: ConfirmationModal,
    batch_operation_focus: [FocusHandle; Operation::ALL.len()],
    queue_bulk_focus: [FocusHandle; Operation::ALL.len()],
    batch_defaults_focus: FocusHandle,
    batch_submit_focus: FocusHandle,
    batch_start_focus: FocusHandle,
    batch_item_focus: HashMap<crate::app::BatchItemId, FocusHandle>,
    page_scroll: SmoothScroll,
    scroll_surface: Option<SurfaceKey>,
    settings_scroll: SmoothScroll,
    settings_page: SettingsPage,
    theme_scroll: [SmoothScroll; 2],
    settings_whole_page_scroll: Rc<Cell<bool>>,
    batch_scroll: SmoothScroll,
    batch_whole_page_scroll: Rc<Cell<bool>>,
    mixer_controls: Option<MixerControls>,
    operation_defaults_controls: Option<operation_defaults::OperationDefaultsControls>,
    upscale_controls: Option<UpscaleControls>,
    upscale_encoding_controls: Option<UpscaleEncodingControls>,
    upscale_quality: Option<UpscaleQualityControl>,
    frame_controls: Option<FramePositionControls>,
    frame_preview: super::frame_preview::view::PreviewSurface,
    frame_deadline: Option<(Instant, Task<()>)>,
    browse_focus: FocusHandle,
    browse_pending: bool,
    file_dialog: FileDialogOwner,
    dialog_origin: Option<InputDialogOrigin>,
    settings_path: Option<PathBuf>,
    themes: super::design::themes::ResolvedThemes,
    theme_message: Option<String>,
    theme_export_id: Option<String>,
    theme_remove_id: Option<String>,
    output_folder_error: Option<String>,
    resolved_output_folder: Option<PathBuf>,
    settings_error: Option<String>,
    settings_dirty: bool,
    typeface_picker: gpui::Entity<TypefacePicker>,
    _typeface_subscription: Subscription,
    default_operation_dropdown: gpui::Entity<super::dropdown::Dropdown>,
    _default_operation_subscription: Subscription,
    window_size_dropdown: gpui::Entity<super::dropdown::Dropdown>,
    window_width_input: gpui::Entity<super::text_input::TextInput>,
    window_height_input: gpui::Entity<super::text_input::TextInput>,
    _window_preference_subscriptions: [Subscription; 3],
    _window_bounds_subscription: Option<Subscription>,
    window_geometry_save: Option<Task<()>>,
    window_preference_error: Option<String>,
    font_size_input: gpui::Entity<super::text_input::TextInput>,
    _font_size_subscription: Subscription,
    ui_zoom_input: gpui::Entity<super::text_input::TextInput>,
    _ui_zoom_subscription: Subscription,
    corner_radius_slider: gpui::Entity<super::slider::Slider>,
    _corner_radius_subscription: Subscription,
    window_opacity_slider: gpui::Entity<super::slider::Slider>,
    _window_opacity_subscription: Subscription,
    contrast_slider: gpui::Entity<super::slider::Slider>,
    _contrast_subscription: Subscription,
    translucency_focus: FocusHandle,
    translucency_dependents_focus: FocusHandle,
    // The native renderer does not acknowledge transparency requests.
    window_capabilities: settings::WindowCapabilities,
    backdrop_lifecycle: native::BackdropLifecycle,
    exit: ExitState,
    wake: async_channel::Sender<()>,
    progress_wake: MediaProgressWakeOwner,
    // Dropping the root cancels its subscription and closes the wake receiver.
    _background_task: Task<()>,
    _appearance_subscription: Option<Subscription>,
    _motion_subscription: Option<Subscription>,
}

impl ApolloRoot {
    fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        settings_path: Option<PathBuf>,
        preferences: AppSettings,
        settings_error: Option<String>,
    ) -> Self {
        let (wake, receiver) = background::wake_channel();
        let progress_sender = wake.clone();
        let progress_wake =
            MediaProgressWakeOwner::new(move || background::notify(&progress_sender));
        let task = cx.spawn_in(window, async move |root, cx| {
            while receiver.recv().await.is_ok() {
                if root.update_in(cx, Self::settle_background).is_err() {
                    break;
                }
            }
        });
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let themes =
            super::design::themes::ResolvedThemes::load(&preferences, settings_path.as_deref());
        super::design::apply_typeface(preferences.typeface(), cx.text_system());
        super::design::apply_font_size(preferences.font_size());
        super::design::apply_ui_zoom(preferences.ui_zoom());
        super::design::apply_content_width_constraint(preferences.constrain_content_width());
        super::design::apply_corner_radius(preferences.corner_radius());
        super::design::apply_density(preferences.interface_density());
        super::icons::apply_pack(preferences.icon_pack());
        components::apply_help_tooltips(preferences.interface.help_tooltips);
        let reduced = preferences.reduce_motion().resolve(native::reduce_motion());
        cx.set_reduce_motion(reduced);
        super::design::apply_motion(preferences.animation_speed(), reduced);
        let font_size_input = cx.new(|cx| {
            super::text_input::TextInput::new_stepper(
                i16::from(preferences.font_size()),
                "Font size".into(),
                super::number::FONT_SIZE_SPEC,
                window,
                cx,
            )
        });
        let font_size_subscription = cx.subscribe_in(
            &font_size_input,
            window,
            |root, _, changed: &super::text_input::Changed, window, cx| {
                if let Ok(value) = changed.0.parse::<u8>() {
                    root.set_font_size_preference(value, window, cx);
                }
            },
        );
        let ui_zoom_input = cx.new(|cx| {
            super::text_input::TextInput::new_stepper(
                i16::from(preferences.ui_zoom()),
                "UI zoom".into(),
                super::number::UI_ZOOM_SPEC,
                window,
                cx,
            )
        });
        let ui_zoom_subscription = cx.subscribe_in(
            &ui_zoom_input,
            window,
            |root, _, changed: &super::text_input::Changed, window, cx| {
                if let Ok(value) = changed.0.parse::<u8>() {
                    root.set_ui_zoom_preference(value, window, cx);
                }
            },
        );
        let corner_radius_slider = cx.new(|cx| {
            super::slider::Slider::new(
                "corner-radius-slider",
                "Corner radius",
                super::number::CORNER_RADIUS_SPEC,
                preferences.corner_radius(),
                window,
                cx,
            )
        });
        let corner_radius_subscription = cx.subscribe_in(
            &corner_radius_slider,
            window,
            |root, _, changed: &super::slider::SliderChanged, window, cx| {
                root.change_corner_radius(
                    |settings| settings.set_corner_radius(changed.value),
                    changed.settled,
                    window,
                    cx,
                );
            },
        );
        let window_opacity_slider = cx.new(|cx| {
            super::slider::Slider::new(
                "window-opacity-slider",
                "Opacity",
                super::number::WINDOW_OPACITY_SPEC,
                preferences.window_opacity(),
                window,
                cx,
            )
        });
        let window_opacity_subscription = cx.subscribe_in(
            &window_opacity_slider,
            window,
            |root, _, changed: &super::slider::SliderChanged, window, cx| {
                root.set_window_opacity_preference(changed.value, changed.settled, window, cx);
            },
        );
        let window_capabilities = settings::WindowCapabilities {
            composition: !std::env::var("GPUI_DISABLE_DIRECT_COMPOSITION")
                .is_ok_and(|value| value == "true" || value == "1"),
            mica: native::mica_available(),
            high_contrast: native::high_contrast_enabled(),
        };
        let contrast_slider = cx.new(|cx| {
            super::slider::Slider::new(
                "contrast-slider",
                "Increase contrast",
                super::number::CONTRAST_SPEC,
                preferences.effective_contrast(window_capabilities).value(),
                window,
                cx,
            )
        });
        let contrast_subscription = cx.subscribe_in(
            &contrast_slider,
            window,
            |root, _, changed: &super::slider::SliderChanged, window, cx| {
                root.set_contrast_preference(changed.value, changed.settled, window, cx);
            },
        );
        let typeface_picker = cx.new(TypefacePicker::new);
        let typeface_subscription = cx.subscribe_in(
            &typeface_picker,
            window,
            |root, _, selected: &FamilySelected, window, cx| {
                root.set_typeface_preference(&selected.0, window, cx);
            },
        );
        let default_operation_dropdown = cx.new(|cx| {
            super::dropdown::Dropdown::new(
                "Default operation",
                &settings_view::DEFAULT_OPERATION_LABELS,
                settings_view::default_operation_index(preferences.interface.default_operation),
                cx,
            )
        });
        let default_operation_subscription = cx.subscribe_in(
            &default_operation_dropdown,
            window,
            |root, _, selected: &super::dropdown::Selected, window, cx| {
                if let Some(&value) = settings_view::DEFAULT_OPERATIONS.get(selected.0) {
                    root.change_interface(
                        |preferences| preferences.default_operation = value,
                        window,
                        cx,
                    );
                }
            },
        );
        let window_preferences = preferences.interface.window;
        let window_size_dropdown = cx.new(|cx| {
            super::dropdown::Dropdown::new(
                "Default window size",
                &settings_view::WINDOW_SIZE_LABELS,
                settings_view::window_size_index(window_preferences.size),
                cx,
            )
        });
        let window_size_subscription = cx.subscribe_in(
            &window_size_dropdown,
            window,
            |root, _, selected: &super::dropdown::Selected, window, cx| {
                if let Some(&value) = settings_view::WINDOW_SIZES.get(selected.0) {
                    root.change_interface(|p| p.window.size = value, window, cx);
                }
            },
        );
        let window_width_input = cx.new(|cx| {
            super::text_input::TextInput::new_stepper(
                window_preferences.custom_width as i16,
                "Window width".into(),
                super::number::WINDOW_WIDTH_SPEC,
                window,
                cx,
            )
        });
        let window_height_input = cx.new(|cx| {
            super::text_input::TextInput::new_stepper(
                window_preferences.custom_height as i16,
                "Window height".into(),
                super::number::WINDOW_HEIGHT_SPEC,
                window,
                cx,
            )
        });
        let width_subscription = cx.subscribe_in(
            &window_width_input,
            window,
            |root, _, changed: &super::text_input::Changed, window, cx| {
                if let Ok(value) = changed.0.parse::<u16>() {
                    root.change_interface(|p| p.window.custom_width = value, window, cx);
                }
            },
        );
        let height_subscription = cx.subscribe_in(
            &window_height_input,
            window,
            |root, _, changed: &super::text_input::Changed, window, cx| {
                if let Ok(value) = changed.0.parse::<u16>() {
                    root.change_interface(|p| p.window.custom_height = value, window, cx);
                }
            },
        );
        let core = Application::with_settings(preferences);
        let dialog_wake = wake.clone();
        let file_dialog = FileDialogOwner::new(
            move || background::notify(&dialog_wake),
            WindowOwner::from_window(window),
            cx.foreground_executor().clone(),
        );
        let mut root = Self {
            entrance: Default::default(),
            core,
            shortcut_actions: RefCell::new(HashMap::new()),
            shortcut_edit: None,
            shortcut_space_down: false,
            shortcut_focus: Command::ALL
                .into_iter()
                .map(|command| (command, cx.focus_handle().tab_stop(true).tab_index(0)))
                .collect(),
            open_focus: cx.focus_handle().tab_stop(true).tab_index(0),
            picker_focus: None,
            external_drop: ExternalDrop::default(),
            output_controls: None,
            format_control: None,
            shared_timestamp: None,
            pending_batch_operation: None,
            confirmation_modal: ConfirmationModal::new(cx),
            batch_operation_focus: std::array::from_fn(|_| {
                cx.focus_handle().tab_stop(true).tab_index(0)
            }),
            queue_bulk_focus: std::array::from_fn(|_| {
                cx.focus_handle().tab_stop(true).tab_index(0)
            }),
            batch_defaults_focus: cx.focus_handle().tab_stop(true).tab_index(0),
            batch_submit_focus: cx.focus_handle().tab_stop(true).tab_index(0),
            batch_start_focus: cx.focus_handle().tab_stop(true).tab_index(0),
            batch_item_focus: HashMap::new(),
            page_scroll: SmoothScroll::vertical(cx.entity_id()),
            scroll_surface: None,
            settings_scroll: SmoothScroll::vertical(cx.entity_id()),
            settings_page: SettingsPage::Appearance,
            theme_scroll: std::array::from_fn(|_| SmoothScroll::horizontal(cx.entity_id())),
            settings_whole_page_scroll: Rc::new(Cell::new(false)),
            batch_scroll: SmoothScroll::vertical(cx.entity_id()),
            batch_whole_page_scroll: Rc::new(Cell::new(true)),
            mixer_controls: None,
            operation_defaults_controls: None,
            upscale_controls: None,
            upscale_encoding_controls: None,
            upscale_quality: None,
            frame_preview: Default::default(),
            frame_controls: None,
            frame_deadline: None,
            browse_focus: cx.focus_handle().tab_stop(true).tab_index(0),
            browse_pending: false,
            file_dialog,
            dialog_origin: None,
            settings_path,
            themes,
            theme_message: None,
            theme_export_id: None,
            theme_remove_id: None,
            output_folder_error: None,
            resolved_output_folder: None,
            settings_error,
            settings_dirty: false,
            typeface_picker,
            _typeface_subscription: typeface_subscription,
            default_operation_dropdown,
            _default_operation_subscription: default_operation_subscription,
            window_size_dropdown,
            window_width_input,
            window_height_input,
            _window_preference_subscriptions: [
                window_size_subscription,
                width_subscription,
                height_subscription,
            ],
            _window_bounds_subscription: None,
            window_geometry_save: None,
            window_preference_error: None,
            font_size_input,
            _font_size_subscription: font_size_subscription,
            ui_zoom_input,
            _ui_zoom_subscription: ui_zoom_subscription,
            corner_radius_slider,
            _corner_radius_subscription: corner_radius_subscription,
            window_opacity_slider,
            _window_opacity_subscription: window_opacity_subscription,
            contrast_slider,
            _contrast_subscription: contrast_subscription,
            translucency_focus: cx.focus_handle().tab_stop(true).tab_index(0),
            translucency_dependents_focus: cx.focus_handle().tab_stop(false),
            window_capabilities,
            backdrop_lifecycle: native::BackdropLifecycle::default(),
            focus,
            whole_page_scroll: Rc::new(Cell::new(true)),
            dialog_focus: cx.focus_handle().tab_stop(true).tab_index(0),
            retry_focus: cx.focus_handle().tab_stop(true).tab_index(0),
            previous_focus: None,
            queue_confirmation: None,
            active_cancel_focus: cx.focus_handle().tab_stop(true).tab_index(0),
            clear_finished_focus: cx.focus_handle().tab_stop(true).tab_index(0),
            queue_removal: None,
            bulk_edit_confirmation: None,
            queue_cancel_focus: cx.focus_handle().tab_stop(true).tab_index(0),
            queue_back_focus: cx.focus_handle().tab_stop(true).tab_index(0),
            batch_add_focus: cx.focus_handle().tab_stop(true).tab_index(0),
            waiting_focus: HashMap::new(),
            finished_focus: HashMap::new(),
            pending_entry_focus: HashMap::new(),
            expanded_failure: None,
            finished_error: None,
            exit: ExitState::Open,
            wake,
            progress_wake,
            _background_task: task,
            _appearance_subscription: None,
            _motion_subscription: None,
        };
        cx.set_window_appearance(native_window_appearance(root.core.settings.theme()));
        if !root.apply_window_background(window) {
            // Keep the saved preference, but render an opaque fallback if
            // the native material cannot be established at startup.
            root.window_capabilities.composition = false;
        }
        root._appearance_subscription =
            Some(cx.observe_window_appearance(window, |root, window, cx| {
                root.refresh_os_motion(window, cx);
                root.refresh_high_contrast(window, cx);
                if root.core.settings.theme() == ThemePreference::System {
                    cx.notify();
                }
            }));
        // Pinned GPUI does not expose SPI_SETCLIENTAREAANIMATION notifications.
        // Recheck on activation instead of polling or subclassing the native window.
        root._motion_subscription =
            Some(cx.observe_window_activation(window, |root, window, cx| {
                if window.is_window_active() {
                    root.refresh_os_motion(window, cx);
                    root.refresh_high_contrast(window, cx);
                }
            }));
        root._window_bounds_subscription =
            Some(cx.observe_window_bounds(window, |root, window, cx| {
                root.schedule_window_geometry_save(window, cx);
            }));
        root.retry_discovery();
        let weak = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            // Defer the decision until GPUI has returned the window to the app.
            let _ = weak.update(cx, |root, cx| {
                if root.exit == ExitState::Open {
                    cx.defer_in(window, Self::request_close);
                }
            });
            false
        });
        root
    }

    fn retry_discovery(&mut self) -> bool {
        if self.exit != ExitState::Open
            || self.core.discovery.is_pending()
            || !matches!(self.core.discovery.state(), MediaToolsState::Unavailable(_))
        {
            return false;
        }
        let sender = self.wake.clone();
        self.core
            .discovery
            .start(move || background::notify(&sender));
        true
    }

    fn can_open_files(&self) -> bool {
        self.can_navigate()
            && matches!(
                self.core.navigation(),
                NavigationState::NoSource | NavigationState::SourceWorkspace { .. }
            )
            && self.core.can_accept_source_paths()
    }

    fn render_open_button(
        &self,
        has_source: bool,
        palette: Palette,
        window: &Window,
        cx: &Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let mut open = Button::new(
            "open-files",
            if has_source {
                "Change file"
            } else {
                "Open files"
            },
            Tone::Standard,
        );
        open.alternate_labels = &["Open files", "Change file"];
        if self.file_dialog.is_pending() && !self.browse_pending {
            open.state = ActionState::Busy;
        } else if self.can_open_files() {
            open.state = ActionState::Enabled(self.shortcut_click(
                Command::OpenFiles,
                cx,
                |root, window, cx| {
                    if !root.can_open_files() {
                        return;
                    }
                    window.focus(&root.open_focus, cx);
                    root.start_file_dialog(
                        FileDialogRequest::OpenSources {
                            initial_directory: None,
                            target: DialogTarget::BatchInput,
                        },
                        window,
                        cx,
                    );
                },
            ));
        }
        let open = open.render(palette, window);
        if self.can_open_files() {
            open.track_focus(&self.open_focus)
        } else {
            open
        }
    }

    fn render_close_source_button(
        &self,
        label: &'static str,
        palette: Palette,
        window: &Window,
        cx: &Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let mut close = Button::new("close-source", label, Tone::Quiet);
        if self.exit == ExitState::Open && !self.file_dialog.is_pending() {
            close.state = ActionState::Enabled(Box::new(cx.listener(|root, _, window, cx| {
                root.close_source(window, cx);
            })));
        }
        close.render_icon(components::IconRole::Back, palette, window)
    }

    fn can_append_batch_files(&self) -> bool {
        self.can_navigate()
            && self.core.navigation() == NavigationState::BatchSetup
            && self.core.discovery.ready().is_some()
            && self
                .core
                .batch_availability()
                .is_some_and(|availability| availability.can_add_files)
    }

    fn can_drop_files(&self) -> bool {
        self.can_open_files() || self.can_add_queue_files() || self.can_append_batch_files()
    }

    fn add_batch_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.can_append_batch_files() {
            self.start_file_dialog(
                FileDialogRequest::OpenSources {
                    initial_directory: None,
                    target: DialogTarget::BatchAppend,
                },
                window,
                cx,
            );
        }
    }

    fn can_add_queue_files(&self) -> bool {
        self.can_navigate()
            && self.core.queue_origin().is_some()
            && self.core.can_accept_source_paths()
    }

    fn add_queue_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_add_queue_files() {
            return;
        }
        let progress = &mut self.progress_wake;
        if matches!(
            self.core
                .queue_action(crate::app::QueueAction::AddFiles, || progress.begin()),
            crate::app::queue::QueueEffect::AddFiles
        ) {
            window.focus(&self.open_focus, cx);
            self.start_file_dialog(
                FileDialogRequest::OpenSources {
                    initial_directory: None,
                    target: DialogTarget::BatchInput,
                },
                window,
                cx,
            );
        }
    }

    fn queue_controls(&self) -> queue::Controls {
        queue::Controls::for_app(&self.core)
    }

    fn dispatch_queue_action(
        &mut self,
        action: QueueAction,
        expected_job: Option<JobId>,
        cx: &mut Context<Self>,
    ) {
        if !self.can_navigate() || self.core.queue_origin().is_none() {
            return;
        }
        if !self.queue_controls().allows(action, expected_job) {
            self.core.queue_action_error =
                Some("The queue has changed. Check its current state before trying again.".into());
            cx.notify();
            return;
        }
        let progress = &mut self.progress_wake;
        if matches!(
            self.core.queue_action(action, || progress.begin()),
            crate::app::queue::QueueEffect::Handled(false)
        ) {
            self.core.queue_action_error.get_or_insert_with(|| "The action could not be completed. Check the current queue state and try again if available.".into());
        }
        cx.notify();
    }

    fn dispatch_waiting_action(
        &mut self,
        id: JobId,
        action: WaitingAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_navigate() || self.core.queue_origin().is_none() {
            return;
        }
        let Some(controls) = WaitingControls::for_job(self.core.queue.scheduler(), id) else {
            self.core.queue_action_error = Some("This job is no longer waiting.".into());
            window.focus(&self.queue_back_focus, cx);
            cx.notify();
            return;
        };
        if !controls.allows(action) {
            self.core.queue_action_error =
                Some("The waiting order has changed. Choose an available move.".into());
            self.focus_waiting_after(id, controls.index, action, window, cx);
            cx.notify();
            return;
        }
        let target = WaitingTarget::Admitted(id);
        if action == WaitingAction::Remove {
            if let Some(focus) = self.waiting_focus.get(&(id, action)) {
                window.focus(focus, cx);
            }
            self.request_queue_removal(Some(target), window, cx);
            return;
        }
        if action == WaitingAction::Duplicate {
            self.core.duplicate_waiting(target);
            cx.notify();
            return;
        }
        if action == WaitingAction::Edit {
            if self.core.open_waiting_job(id) {
                if let Some(entry) = self.core.source_workspace_entry_id() {
                    self.pending_entry_focus
                        .entry((entry, WaitingAction::Edit))
                        .or_insert_with(|| cx.focus_handle().tab_stop(true).tab_index(0));
                }
                self.invalidate_drag();
                self.resume_frame_position(cx);
                window.focus(&self.focus, cx);
            }
            cx.notify();
            return;
        }
        let Some(command) = action.command(id) else {
            return;
        };
        let progress = &mut self.progress_wake;
        match self.core.queue_action(command, || progress.begin()) {
            QueueEffect::Handled(true) => {
                self.focus_waiting_after(id, controls.index, action, window, cx)
            }
            _ => {
                self.core.queue_action_error.get_or_insert_with(|| {
                    "The waiting job could not be changed. Check the queue and try again.".into()
                });
            }
        }
        cx.notify();
    }

    fn dispatch_pending_action(
        &mut self,
        id: QueueEntryId,
        action: WaitingAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_navigate() || self.core.queue_origin().is_none() {
            return;
        }
        let target = WaitingTarget::Pending(id);
        if !self.core.queue.can_remove(target) {
            return;
        }
        match action {
            WaitingAction::Remove => {
                if let Some(focus) = self.pending_entry_focus.get(&(id, action)) {
                    window.focus(focus, cx);
                }
                self.request_queue_removal(Some(target), window, cx);
            }
            WaitingAction::Duplicate => {
                self.core.duplicate_waiting(target);
            }
            WaitingAction::Earlier | WaitingAction::Later => {
                if self
                    .core
                    .queue
                    .move_pending(id, action == WaitingAction::Earlier)
                {
                    self.core.queue_action_error = None;
                    let ids: Vec<_> = self.core.queue.entries.pending_ids().collect();
                    let Some(index) = ids.iter().position(|entry| *entry == id) else {
                        return;
                    };
                    let focus_action = match action {
                        WaitingAction::Earlier if index == 0 => WaitingAction::Later,
                        WaitingAction::Later if index + 1 == ids.len() => WaitingAction::Earlier,
                        _ => action,
                    };
                    if let Some(focus) = self.pending_entry_focus.get(&(id, focus_action)) {
                        window.focus(focus, cx);
                    }
                }
            }
            WaitingAction::Edit => {
                if self.core.open_queue_entry(id) {
                    self.invalidate_drag();
                    self.resume_frame_position(cx);
                    window.focus(&self.focus, cx);
                }
            }
        }
        cx.notify();
    }

    fn request_queue_removal(
        &mut self,
        target: Option<WaitingTarget>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_navigate() || self.core.queue_origin().is_none() {
            return;
        }
        let (removal, message, index) = if let Some(target) = target {
            if !self.core.queue.can_remove(target) {
                return;
            }
            let Some(name) = self.core.queue.waiting_name(target) else {
                return;
            };
            let index = match target {
                WaitingTarget::Pending(id) => self
                    .core
                    .queue
                    .entries
                    .pending_ids()
                    .position(|entry| entry == id),
                WaitingTarget::Admitted(id) => self
                    .core
                    .queue
                    .scheduler()
                    .waiting_jobs()
                    .position(|job| job.id() == id),
            };
            (
                QueueRemoval::One(target),
                format!(
                    "Remove {name} and its configuration from the queue? The source and existing output files are kept."
                ),
                index,
            )
        } else {
            let Some(QueueRemoval::All(targets)) = self.core.queue.removal_all() else {
                return;
            };
            let message = format!(
                "Remove {} unfinished jobs and their configurations? Finished records, source files and existing outputs are kept.",
                targets.len()
            );
            (QueueRemoval::All(targets), message, None)
        };
        self.invalidate_drag();
        self.previous_focus = window.focused(cx);
        self.queue_removal = Some((removal, message, index));
        self.confirmation_modal.focus_cancel(window, cx);
        cx.notify();
    }

    fn resolve_queue_removal(
        &mut self,
        confirmed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((removal, _, index)) = self.queue_removal.take() else {
            return;
        };
        let target = match &removal {
            QueueRemoval::One(target) => Some(*target),
            QueueRemoval::All(_) => None,
        };
        let previous = self.previous_focus.take();
        let changed = confirmed
            && self.can_navigate()
            && self.core.queue_origin().is_some()
            && self.core.queue.confirm_removal(removal);
        if confirmed && !changed {
            self.core.queue_action_error =
                Some("The selected jobs are no longer eligible for removal.".into());
        } else if changed {
            self.core.queue_action_error = None;
        }
        let surviving_focus = match target {
            Some(WaitingTarget::Pending(id)) => {
                if self.core.queue.can_remove(WaitingTarget::Pending(id)) {
                    previous.clone()
                } else {
                    let mut ids = self.core.queue.entries.pending_ids();
                    ids.nth(index.unwrap_or(0))
                        .or_else(|| self.core.queue.entries.pending_ids().last())
                        .and_then(|id| {
                            self.pending_entry_focus
                                .get(&(id, WaitingAction::Remove))
                                .cloned()
                        })
                }
            }
            Some(WaitingTarget::Admitted(id)) => {
                if self.core.queue.can_remove(WaitingTarget::Admitted(id)) {
                    previous.clone()
                } else {
                    queue::waiting_focus_after(
                        self.core.queue.scheduler(),
                        id,
                        index.unwrap_or(0),
                        WaitingAction::Remove,
                    )
                    .and_then(|key| self.waiting_focus.get(&key).cloned())
                }
            }
            None if !changed && self.core.queue.can_remove_all() => previous,
            None => None,
        };
        window.focus(
            &surviving_focus.unwrap_or_else(|| self.queue_back_focus.clone()),
            cx,
        );
        cx.notify();
    }

    fn queue_removal_view(
        &self,
        palette: Palette,
        window: &Window,
        cx: &Context<Self>,
    ) -> gpui::Deferred {
        let (removal, message, _) = self.queue_removal.as_ref().expect("open queue removal");
        let (title, label) = match removal {
            QueueRemoval::One(_) => ("Remove job?", "Remove job"),
            QueueRemoval::All(_) => ("Remove all?", "Remove all"),
        };
        let mut keep = Button::new("keep-jobs", "Keep", Tone::Standard);
        keep.state =
            ActionState::Enabled(Box::new(cx.listener(|root, _, window, cx| {
                root.resolve_queue_removal(false, window, cx)
            })));
        let mut remove = Button::new("confirm-remove-jobs", label, Tone::Primary);
        remove.state =
            ActionState::Enabled(Box::new(cx.listener(|root, _, window, cx| {
                root.resolve_queue_removal(true, window, cx)
            })));
        self.confirmation_modal
            .render(title, message, keep, remove, palette, window)
    }

    fn dispatch_finished_action(
        &mut self,
        id: JobId,
        action: FinishedAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_navigate() || self.core.queue_origin().is_none() {
            return;
        }
        let Some(job) = self
            .core
            .queue
            .scheduler()
            .jobs()
            .iter()
            .find(|job| job.id() == id)
        else {
            window.focus(&self.queue_back_focus, cx);
            cx.notify();
            return;
        };
        if !action.allows(job)
            || (action == FinishedAction::CopyDetails && self.expanded_failure != Some(id))
        {
            return;
        }
        if let Some(focus) = self.finished_focus.get(&(id, action)) {
            window.focus(focus, cx);
        }
        match action {
            FinishedAction::Details => {
                self.expanded_failure = (self.expanded_failure != Some(id)).then_some(id);
            }
            FinishedAction::CopyDetails => {
                if let Some(details) = queue::failure_details(job) {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(details));
                }
            }
            _ => {
                let Some(command) = action.command(id) else {
                    return;
                };
                self.finished_error = None;
                let progress = &mut self.progress_wake;
                match self.core.queue_action(command, || progress.begin()) {
                    QueueEffect::Handled(true) => {}
                    QueueEffect::Output(action, output) => {
                        self.core
                            .settle_output_action(action, &output, action.run(&output));
                    }
                    _ => {
                        self.core.queue_action_error.get_or_insert_with(|| "The job action is no longer available. Check the queue and try again.".into());
                    }
                }
                self.finished_error = self.core.queue_action_error.take().map(|error| (id, error));
            }
        }
        cx.notify();
    }

    fn focus_waiting_after(
        &self,
        id: JobId,
        previous_index: usize,
        action: WaitingAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target =
            queue::waiting_focus_after(self.core.queue.scheduler(), id, previous_index, action);
        let focus = target
            .and_then(|target| self.waiting_focus.get(&target))
            .unwrap_or(&self.queue_back_focus);
        window.focus(focus, cx);
    }

    fn finish_queue_edit(&mut self, save: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_navigate()
            || !matches!(self.core.navigation(), NavigationState::QueueEdit { .. })
        {
            return;
        }
        let Some(edit) = self.core.queue_edit() else {
            return;
        };
        let id = edit.job_id;
        if save && !self.core.save_queue_edit() {
            cx.notify();
            return;
        }
        if self.core.finish_queue_edit().is_some() {
            self.invalidate_drag();
            self.resume_frame_position(cx);
            if let Some(controls) = WaitingControls::for_job(self.core.queue.scheduler(), id) {
                self.focus_waiting_after(id, controls.index, WaitingAction::Edit, window, cx);
            } else {
                window.focus(&self.queue_back_focus, cx);
            }
        }
        cx.notify();
    }

    fn request_queue_confirmation(
        &mut self,
        action: QueueAction,
        expected_job: Option<JobId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_navigate() || self.core.queue_origin().is_none() {
            return;
        }
        let (target, message, focus) = match action {
            QueueAction::CancelCurrent if self.queue_controls().allows(action, expected_job) => {
                let Some(id) = expected_job else {
                    return;
                };
                let Some(job) = self
                    .core
                    .queue
                    .scheduler()
                    .jobs()
                    .iter()
                    .find(|job| job.id() == id)
                else {
                    return;
                };
                let path = &job.media().path;
                let name = path
                    .file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy();
                (
                    QueueConfirmation::CancelJob(id),
                    format!(
                        "Cancel {name} ({})? Other queued jobs continue according to the current run state. Source and completed files are kept.",
                        job.operation().display_name()
                    ),
                    self.active_cancel_focus.clone(),
                )
            }
            QueueAction::CancelQueue if self.queue_controls().cancel_queue => {
                let target = self.core.queue.cancellation_targets();
                let QueueConfirmation::CancelQueue { jobs, pending } = &target else {
                    unreachable!()
                };
                let message = format!(
                    "Cancel {} unfinished jobs and stop processing? Finished records, source files and completed files are kept.",
                    jobs.len() + pending.len()
                );
                (target, message, self.queue_cancel_focus.clone())
            }
            QueueAction::ClearFinished => {
                let target = self.core.queue.finished_targets();
                let QueueConfirmation::ClearFinished { jobs, pending } = &target else {
                    unreachable!()
                };
                let count = jobs.len() + pending.len();
                if count == 0 {
                    return;
                }
                (
                    target,
                    format!(
                        "Remove {count} finished records? Source and completed files are kept."
                    ),
                    self.clear_finished_focus.clone(),
                )
            }
            _ => return,
        };
        self.invalidate_drag();
        self.previous_focus = Some(focus);
        self.queue_confirmation = Some((target, message));
        self.confirmation_modal.focus_cancel(window, cx);
        cx.notify();
    }

    fn resolve_queue_confirmation(
        &mut self,
        confirmed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((target, _)) = self.queue_confirmation.take() else {
            return;
        };
        let previous = self.previous_focus.take();
        let active = match &target {
            QueueConfirmation::CancelJob(id) => Some(*id),
            _ => None,
        };
        let clearing = matches!(&target, QueueConfirmation::ClearFinished { .. });
        if confirmed && self.can_navigate() && self.core.queue_origin().is_some() {
            if self.core.confirm_queue_action(target) {
                self.core.queue_action_error = None;
                if clearing {
                    let scheduler = self.core.queue.scheduler();
                    if self
                        .expanded_failure
                        .is_some_and(|id| !scheduler.jobs().iter().any(|job| job.id() == id))
                    {
                        self.expanded_failure = None;
                    }
                    if self
                        .finished_error
                        .as_ref()
                        .is_some_and(|(id, _)| !scheduler.jobs().iter().any(|job| job.id() == *id))
                    {
                        self.finished_error = None;
                    }
                }
            } else {
                self.core.queue_action_error =
                    Some("The selected jobs are no longer eligible for this action.".into());
            }
        }
        let survives = if clearing {
            let QueueConfirmation::ClearFinished { jobs, pending } =
                self.core.queue.finished_targets()
            else {
                unreachable!()
            };
            !jobs.is_empty() || !pending.is_empty()
        } else if let Some(id) = active {
            self.queue_controls().cancel_job == Some(id)
        } else {
            self.queue_controls().cancel_queue
        };
        let focus = if survives && self.can_navigate() {
            previous.unwrap_or_else(|| self.queue_back_focus.clone())
        } else {
            self.queue_back_focus.clone()
        };
        window.focus(&focus, cx);
        cx.notify();
    }

    fn queue_confirmation_view(
        &self,
        palette: Palette,
        window: &Window,
        cx: &Context<Self>,
    ) -> gpui::Deferred {
        let (target, message) = self
            .queue_confirmation
            .as_ref()
            .expect("open queue confirmation");
        let (title, label) = match target {
            QueueConfirmation::CancelJob(_) => ("Cancel job?", "Cancel job"),
            QueueConfirmation::CancelQueue { .. } => ("Cancel queue?", "Cancel queue"),
            QueueConfirmation::ClearFinished { .. } => ("Clear finished?", "Clear finished"),
        };
        let mut keep = Button::new("keep-queue-records", "Keep", Tone::Standard);
        keep.state =
            ActionState::Enabled(Box::new(cx.listener(|root, _, window, cx| {
                root.resolve_queue_confirmation(false, window, cx)
            })));
        let mut confirm = Button::new("confirm-queue-action", label, Tone::Primary);
        confirm.state =
            ActionState::Enabled(Box::new(cx.listener(|root, _, window, cx| {
                root.resolve_queue_confirmation(true, window, cx)
            })));
        self.confirmation_modal
            .render(title, message, keep, confirm, palette, window)
    }

    fn accept_drop(&mut self, paths: &ExternalPaths, window: &mut Window, cx: &mut Context<Self>) {
        let allowed = self.can_drop_files() && !paths.paths().is_empty();
        let Some(origin) = self.external_drop.take(&self.core, allowed) else {
            return;
        };
        let target = if self.core.navigation() == NavigationState::BatchSetup {
            DialogTarget::BatchAppend
        } else {
            DialogTarget::BatchInput
        };
        self.apply_dialog(
            origin,
            FileDialogCompletion {
                target,
                outcome: DialogOutcome::SelectedMany(paths.paths().to_vec()),
            },
        );
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn close_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.exit != ExitState::Open
            || self.file_dialog.is_pending()
            || !matches!(
                self.core.navigation(),
                NavigationState::SourceWorkspace { .. }
            )
        {
            return;
        }
        let entry_id = self.core.source_workspace_entry_id();
        let returns_to_queue = self.core.source_workspace_return_to().is_some();
        self.core.close_source();
        self.resume_frame_position(cx);
        self.invalidate_drag();
        if returns_to_queue
            && let Some(focus) =
                entry_id.and_then(|id| self.pending_entry_focus.get(&(id, WaitingAction::Edit)))
        {
            window.focus(focus, cx);
        } else {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    /// A single action feeds both its rendered button and the shortcut router.
    /// Only enabled, currently presented commands are registered.
    fn shortcut_click(
        &self,
        command: Command,
        cx: &Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> components::Click {
        let action: ShortcutAction = Rc::new(action);
        self.shortcut_actions
            .borrow_mut()
            .insert(command, action.clone());
        Box::new(cx.listener(move |root, _, window, cx| action(root, window, cx)))
    }

    fn dispatch_shortcut(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_navigate() {
            return;
        }
        let Some(chord) = super::shortcuts::chord(event) else {
            return;
        };
        let Some(command) = self
            .core
            .settings
            .shortcuts
            .resolve(self.core.navigation(), &chord)
        else {
            return;
        };
        if chord != "escape" && super::shortcuts::local_input(window) {
            return;
        }
        let action = self.shortcut_actions.borrow().get(&command).cloned();
        if let Some(action) = action {
            // GPUI buttons activate on key-up. A consumed Space shortcut must
            // not also click the focused button when the key is released.
            if super::shortcuts::plain_space(event) {
                self.shortcut_space_down = true;
            }
            // Held keys must not repeatedly submit jobs, toggle views, or
            // open dialogs. Frame jumps alone intentionally support repeat.
            if !event.is_held
                || matches!(
                    command,
                    Command::PreviousFrame
                        | Command::NextFrame
                        | Command::PreviousFrames
                        | Command::NextFrames
                )
            {
                action(self, window, cx);
            }
            cx.stop_propagation();
        }
    }

    fn can_navigate(&self) -> bool {
        self.exit == ExitState::Open
            && self.pending_batch_operation.is_none()
            && self.bulk_edit_confirmation.is_none()
            && self.theme_remove_id.is_none()
            && self.shortcut_edit.is_none()
            && self.queue_confirmation.is_none()
            && self.queue_removal.is_none()
            && !self.file_dialog.is_pending()
    }

    fn operation_editing_enabled(&self) -> bool {
        self.can_navigate()
            && match self.core.navigation() {
                NavigationState::SourceWorkspace { .. } => self.core.source_workspace_is_editable(),
                NavigationState::QueueEdit { .. } | NavigationState::BatchEdit => true,
                _ => false,
            }
    }

    fn navigate(
        &mut self,
        enter: fn(&mut Application) -> bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_navigate() {
            return;
        }
        if enter(&mut self.core) {
            if matches!(self.core.navigation(), NavigationState::Settings { .. }) {
                self.reload_themes();
                self.settings_page = SettingsPage::Appearance;
                self.theme_message = None;
                self.settings_scroll = SmoothScroll::vertical(cx.entity_id());
                self.theme_scroll =
                    std::array::from_fn(|_| SmoothScroll::horizontal(cx.entity_id()));
                self.settings_whole_page_scroll.set(false);
            }
            self.invalidate_drag();
            self.resume_frame_position(cx);
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_navigate() {
            return;
        }
        match self.core.navigation() {
            NavigationState::Queue { .. } => self.core.return_from_queue(),
            NavigationState::Settings { .. } => {
                self.cancel_appearance_drags(cx);
                self.persist_settings();
                self.core.return_from_settings();
            }
            NavigationState::QueueEdit { .. } => {
                self.finish_queue_edit(false, window, cx);
                return;
            }
            NavigationState::BatchEdit => {
                self.finish_batch_edit(false, window, cx);
                return;
            }
            NavigationState::BatchSetup => {
                self.core.finish_batch_setup();
            }
            _ => return,
        }
        self.invalidate_drag();
        self.resume_frame_position(cx);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn request_batch_operation(
        &mut self,
        operation: Operation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_navigate() || self.core.navigation() != NavigationState::BatchSetup {
            return;
        }
        let Some(batch) = self.core.batch_setup.as_ref() else {
            return;
        };
        if batch.operation == operation {
            return;
        }
        if batch.has_custom_settings() {
            self.invalidate_drag();
            self.pending_batch_operation = Some(operation);
            self.confirmation_modal.focus_cancel(window, cx);
        } else {
            let before = self.core.settings.clone();
            self.core.select_batch_operation(operation);
            self.persist_changed_settings(&before);
        }
        cx.notify();
    }

    fn resolve_batch_operation(
        &mut self,
        confirmed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(operation) = self.pending_batch_operation.take() else {
            return;
        };
        if self.can_navigate() && self.core.navigation() == NavigationState::BatchSetup {
            if confirmed {
                let before = self.core.settings.clone();
                self.core.select_batch_operation(operation);
                self.persist_changed_settings(&before);
            }
            if let Some(index) = Operation::ALL.iter().position(|item| *item == operation) {
                window.focus(&self.batch_operation_focus[index], cx);
            }
        }
        cx.notify();
    }

    fn enqueue_batch(&mut self, start_now: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_navigate() || self.core.navigation() != NavigationState::BatchSetup {
            return;
        }

        let progress = &mut self.progress_wake;
        if self.core.submit_batch(start_now, || progress.begin()) {
            self.invalidate_drag();
            self.resume_frame_position(cx);
            window.focus(&self.queue_back_focus, cx);
        } else if let Some(id) = self.core.batch_setup.as_ref().and_then(|batch| {
            batch
                .items
                .iter()
                .find(|item| item.included && item.readiness != crate::app::BatchReadiness::Ready)
                .map(|item| item.id)
        }) && let Some(focus) = self.batch_item_focus.get(&id)
        {
            window.focus(focus, cx);
        }
        cx.notify();
    }

    fn batch_operation_view(
        &self,
        operation: Operation,
        palette: Palette,
        window: &Window,
        cx: &Context<Self>,
    ) -> gpui::Deferred {
        let mut cancel = Button::new("keep-batch-operation", "Cancel", Tone::Standard);
        cancel.state = ActionState::Enabled(Box::new(cx.listener(|root, _, window, cx| {
            root.resolve_batch_operation(false, window, cx);
        })));
        let mut change = Button::new("change-batch-operation", "Change operation", Tone::Primary);
        change.state = ActionState::Enabled(Box::new(cx.listener(|root, _, window, cx| {
            root.resolve_batch_operation(true, window, cx);
        })));
        self.confirmation_modal.render(
            &format!("Switch to {}?", operation.label()),
            "Changing operation discards your custom shared or individual settings for this batch.",
            cancel,
            change,
            palette,
            window,
        )
    }

    fn select_operation(&mut self, operation: Operation, cx: &mut Context<Self>) {
        let before = self.core.settings.clone();
        if self.can_navigate() && self.core.select_operation(operation) {
            self.persist_changed_settings(&before);
            self.invalidate_drag();
            self.resume_frame_position(cx);
            // The selector keeps its stable element ID and focus across operation switches.
            cx.notify();
        }
    }

    fn invalidate_drag(&mut self) {
        self.external_drop.invalidate();
    }

    fn ensure_mixer_controls(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use super::{
            audio_mix::{AudioMixPresentation, parse_track_gain},
            text_input::{Changed, TextInput},
        };
        use crate::app::audio_mix::MixerAction;
        let Some((session, media, draft)) = self.core.audio_mix_context() else {
            return;
        };
        if self
            .mixer_controls
            .as_ref()
            .is_none_or(|controls| controls.session != session)
        {
            let tracks = AudioMixPresentation::new(media)
                .tracks
                .into_iter()
                .map(|presentation| {
                    let id = presentation.stream_index;
                    let label = format!("{} (stream {id}) gain", presentation.title);
                    let gain = cx.new(|cx| {
                        TextInput::new_gain(
                            draft.track_gain(id).unwrap_or_default(),
                            label,
                            window,
                            cx,
                        )
                    });
                    let subscription = cx.subscribe(&gain, move |root, _, change: &Changed, cx| {
                        if root.can_navigate()
                            && let Some(value) = parse_track_gain(&change.0)
                            && root
                                .core
                                .edit_audio_mix(session, MixerAction::Gain(id, value))
                        {
                            cx.notify();
                        }
                    });
                    let metadata = match &presentation.metadata {
                        Some(metadata) => format!("Stream {id} · {metadata}"),
                        None => format!("Stream {id}"),
                    };
                    MixerTrackControl {
                        presentation,
                        metadata,
                        gain,
                        _subscription: subscription,
                    }
                })
                .collect();
            let targets = super::audio_mix::TARGET_FIELDS
                .iter()
                .copied()
                .enumerate()
                .map(|(index, field)| {
                    let value = (field.value)(draft.normalization_targets());
                    let input = cx.new(|cx| {
                        TextInput::new_number(value, field.label.to_owned(), field.spec, window, cx)
                    });
                    let subscription =
                        cx.subscribe(&input, move |root, _, change: &Changed, cx| {
                            if !root.can_navigate() {
                                return;
                            }
                            let Some((id, _, draft)) = root.core.audio_mix_context() else {
                                return;
                            };
                            if id != session || !draft.normalization_enabled() {
                                return;
                            }
                            if let Some(value) = field.spec.parse(&change.0) {
                                let mut values = super::audio_mix::TARGET_FIELDS
                                    .map(|field| (field.value)(draft.normalization_targets()));
                                values[index] = value;
                                if root.core.edit_audio_mix(
                                    session,
                                    MixerAction::Targets(
                                        crate::audio_mix::model::LoudnessTargets::from_tenths(
                                            values[0], values[1], values[2],
                                        ),
                                    ),
                                ) {
                                    cx.notify();
                                }
                            }
                        });
                    (input, subscription)
                })
                .collect();
            let shared_gain = self.core.shared_defaults_editor().map(|edit| {
                let gain = cx.new(|cx| {
                    TextInput::new_gain(edit.mix_gain, "Default track gain".into(), window, cx)
                });
                let subscription = cx.subscribe(&gain, move |root, _, change: &Changed, cx| {
                    if root.can_navigate()
                        && let Some(value) = parse_track_gain(&change.0)
                        && let Some(edit) = root.core.shared_defaults_editor_mut(session)
                    {
                        edit.mix_gain = value;
                        cx.notify();
                    }
                });
                (gain, subscription)
            });
            self.mixer_controls = Some(MixerControls {
                session,
                tracks,
                shared_gain,
                targets,
            });
        }
    }

    fn mixer_tracks(
        &mut self,
        palette: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        use crate::app::audio_mix::MixerAction;
        self.ensure_mixer_controls(window, cx);
        let Some((session, _, draft)) = self.core.audio_mix_context() else {
            return components::inline_message("The source is no longer available.", palette);
        };
        let enabled = self.operation_editing_enabled();
        let controls = self
            .mixer_controls
            .as_ref()
            .expect("controls for current source");
        let action = |id, label, action, allowed: bool| {
            let mut button = Button::new(id, label, Tone::Quiet);
            if enabled && allowed {
                button.state =
                    ActionState::Enabled(Box::new(cx.listener(move |root, _, _, cx| {
                        if root.can_navigate() && root.core.edit_audio_mix(session, action) {
                            cx.notify();
                        }
                    })));
            }
            button.render(palette, window)
        };
        let selected_count = draft.selected_count();
        let header = components::section_header(
            "Audio tracks",
            [
                action(
                    "select-all-tracks",
                    "Select all",
                    MixerAction::SelectAll,
                    selected_count < controls.tracks.len(),
                ),
                action(
                    "clear-tracks",
                    "Clear",
                    MixerAction::Clear,
                    selected_count > 0,
                ),
            ],
        );
        let footer = div()
            .flex()
            .items_center()
            .justify_between()
            .flex_wrap()
            .gap(ui_px(M.compact))
            .child(
                TextRole::Secondary
                    .apply(div())
                    .text_color(rgba(palette.secondary()))
                    .child(format!("{selected_count} selected")),
            )
            .child(action(
                "reset-track-gains",
                "Reset gains",
                MixerAction::ResetGains,
                !controls.tracks.is_empty(),
            ));
        let gain_width = ui_px(super::theme::TRACK_GAIN_CONTROL_WIDTH).max(
            components::text_width(window.text_system(), TextRole::Control, "-60.0")
                + components::text_width(window.text_system(), TextRole::Secondary, "dB")
                + ui_px(2. * (M.compact + M.rule) + M.tight),
        );
        let narrow = shell::content_width(window)
            < (ui_px(480. - 2. * M.inset) + gain_width
                - ui_px(super::theme::TRACK_GAIN_CONTROL_WIDTH));
        let rows = controls
            .tracks
            .iter()
            .map(|track| {
                let info = &track.presentation;
                let id = info.stream_index;
                let selected = draft.is_selected(id);
                track.gain.update(cx, |field, _| {
                    field.sync_gain(
                        draft.track_gain(id).unwrap_or_default(),
                        enabled,
                        palette,
                        window,
                    )
                });
                let identity = components::track_choice(
                    ("select-track", id as usize),
                    components::TrackChoice::Multiple,
                    info.title.clone(),
                    track.metadata.clone(),
                    selected,
                    palette,
                    if enabled {
                        Some(Box::new(cx.listener(move |root, _, _, cx| {
                            if root.can_navigate()
                                && root.core.edit_audio_mix(session, MixerAction::Toggle(id))
                            {
                                cx.notify();
                            }
                        })))
                    } else {
                        None
                    },
                )
                .flex_1()
                .when(narrow, |row| row.w_full());
                let gain = div()
                    .flex()
                    .items_center()
                    .gap(ui_px(M.tight))
                    .w(gain_width)
                    .flex_shrink_0()
                    .child(div().flex_1().min_w_0().child(track.gain.clone()))
                    .child(
                        TextRole::Secondary
                            .apply(div())
                            .text_color(rgba(palette.secondary()))
                            .flex_shrink_0()
                            .child("dB"),
                    );
                div()
                    .id(("audio-track", id as usize))
                    .flex()
                    .gap(ui_px(M.compact))
                    .pr(ui_px(M.tight))
                    .rounded(radius_px())
                    .when(selected, |row| row.bg(rgba(palette.hover())))
                    .when(enabled, |row| {
                        row.hover(move |style| style.bg(rgba(palette.hover())))
                    })
                    .when(narrow, |row| {
                        row.flex_col().items_start().pb(ui_px(M.tight))
                    })
                    .when(!narrow, |row| row.items_center())
                    .child(identity)
                    .child(gain.when(narrow, |gain| gain.ml(ui_px(M.compact))))
            })
            .collect::<Vec<_>>();
        div()
            .flex()
            .flex_col()
            .gap(ui_px(super::design::density_metrics().row_gap))
            .w_full()
            .min_w_0()
            .child(header)
            .when(rows.is_empty(), |body| {
                body.child(components::inline_message("No audio tracks.", palette))
            })
            .children(rows)
            .child(footer)
    }

    fn extract_tracks(&mut self, palette: Palette, cx: &mut Context<Self>) -> gpui::Div {
        let Some((session, media, draft)) = self.core.audio_extract_context() else {
            return div();
        };
        let enabled = self.operation_editing_enabled() && !self.output_composing(session, cx);
        let selected = draft.selected_stream_index();
        let presentation = super::audio_extract::AudioExtractPresentation::new(media);
        div()
            .flex()
            .flex_col()
            .gap(ui_px(super::design::density_metrics().row_gap))
            .w_full()
            .min_w_0()
            .child(components::section_header("Audio track", []))
            .children(presentation.tracks.into_iter().map(|track| {
                let id = track.stream_index;
                let checked = selected == Some(id);
                components::track_choice(
                    ("extract-track", id as usize),
                    components::TrackChoice::Single,
                    track.title,
                    track.metadata,
                    checked,
                    palette,
                    if enabled {
                        Some(Box::new(cx.listener(move |root, _, _, cx| {
                            if !root.can_navigate() || root.output_composing(session, cx) {
                                return;
                            }
                            if let Some((media, draft)) = root.core.audio_extract_draft_mut(session)
                                && draft.select_stream(media, id)
                            {
                                cx.notify();
                            }
                        })))
                    } else {
                        None
                    },
                )
                .w_full()
                .when(checked, |row| row.bg(rgba(palette.hover())))
                .when(enabled, |row| {
                    row.hover(move |style| style.bg(rgba(palette.hover())))
                })
            }))
    }

    fn operation_session(&self, operation: Operation) -> Option<u64> {
        if let Some(edit) = self.core.shared_defaults_editor() {
            return (edit.active_operation == operation).then_some(edit.session_id);
        }
        match operation {
            Operation::Remux => self.core.remux_context().map(|context| context.0),
            Operation::AudioMix => self.core.audio_mix_context().map(|context| context.0),
            Operation::AudioExtract => self.core.audio_extract_context().map(|context| context.0),
            Operation::VideoUpscale => self.core.upscale_context().map(|context| context.0),
            Operation::FrameCapture => self
                .core
                .frame_context()
                .map(|(_, editor)| editor.session_id),
        }
    }

    fn mixer_normalization(
        &mut self,
        palette: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        use crate::app::audio_mix::MixerAction;
        self.ensure_mixer_controls(window, cx);
        let Some((session, _, draft)) = self.core.audio_mix_context() else {
            return div();
        };
        let enabled = self.operation_editing_enabled();
        let on = draft.normalization_enabled();
        let targets = draft.normalization_targets();
        let toggle = components::toggle_switch(
            "normalize-output",
            "Loudness normalization",
            on,
            if enabled {
                Some(Box::new(cx.listener(move |root, _, _, cx| {
                    if root.can_navigate()
                        && root
                            .core
                            .edit_audio_mix(session, MixerAction::Normalize(!on))
                    {
                        cx.notify();
                    }
                })))
            } else {
                None
            },
            palette,
        );
        let mut reset = Button::new("reset-normalization", "Reset targets", Tone::Quiet);
        if enabled && on {
            reset.state = ActionState::Enabled(Box::new(cx.listener(move |root, _, _, cx| {
                if root.can_navigate()
                    && root.core.edit_audio_mix(session, MixerAction::ResetTargets)
                {
                    cx.notify();
                }
            })));
        }
        let mut body = div()
            .flex()
            .flex_col()
            .gap(ui_px(M.compact))
            .w_full()
            .child(components::section_header(
                "Loudness normalization",
                [toggle],
            ));
        let controls = self
            .mixer_controls
            .as_ref()
            .expect("mixer controls initialized");
        for (field, (input, _)) in super::audio_mix::TARGET_FIELDS
            .iter()
            .zip(&controls.targets)
        {
            input.update(cx, |input, _| {
                input.sync_number((field.value)(targets), enabled && on, palette, window)
            });
            if on {
                body = body.child(
                    div()
                        .id(field.label)
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(ui_px(M.compact))
                        .child(TextRole::Control.apply(div()).child(field.label))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(ui_px(M.tight))
                                .child(
                                    div()
                                        .w(ui_px(70.).max(
                                            components::text_width(
                                                window.text_system(),
                                                TextRole::Control,
                                                "-70.0",
                                            ) + ui_px(2. * (M.compact + M.rule)),
                                        ))
                                        .child(input.clone()),
                                )
                                .child(
                                    TextRole::Control
                                        .apply(div())
                                        .w(ui_px(38.).max(
                                            ["LUFS", "dBTP", "LU"]
                                                .into_iter()
                                                .map(|unit| {
                                                    components::text_width(
                                                        window.text_system(),
                                                        TextRole::Control,
                                                        unit,
                                                    )
                                                })
                                                .fold(ui_px(0.), |a, b| a.max(b)),
                                        ))
                                        .text_color(rgba(palette.secondary()))
                                        .child(field.spec.unit),
                                ),
                        ),
                );
            }
        }
        if on {
            body = body.child(
                div()
                    .flex()
                    .justify_end()
                    .child(reset.render(palette, window)),
            );
        }
        body
    }

    fn upscale_form(
        &mut self,
        palette: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (gpui::Div, bool) {
        use super::{
            text_input::{Changed, TextInput},
            upscale::{PRESET_TARGETS, parse_custom_dimensions, sizing_preview, target_label},
        };
        use crate::upscale::model::UpscaleTarget;
        let Some((session, media, draft)) = self.core.upscale_context() else {
            return (
                components::inline_message("The source is no longer available.", palette),
                false,
            );
        };
        let enabled = self.operation_editing_enabled();
        let shared = self.core.shared_defaults_editor().is_some();
        let target = draft.target();
        let custom = UpscaleTarget::Custom {
            max_width: 0,
            max_height: 0,
        };
        let mut body = div()
            .flex()
            .flex_col()
            .gap(ui_px(M.related))
            .w_full()
            .child(components::section_header("Resolution", []))
            .child(components::selector(
                PRESET_TARGETS.into_iter().chain([custom]).map(|choice| {
                    let label = target_label(choice);
                    let mut button = Button::new(label, label, Tone::Standard);
                    if enabled {
                        let action = Box::new(cx.listener(move |root, _, _, cx| {
                            if root.can_navigate()
                                && root.core.select_upscale_target(session, choice)
                            {
                                cx.notify();
                            }
                        }));
                        button.state =
                            if target == choice || (target.is_custom() && choice.is_custom()) {
                                ActionState::Selected(action)
                            } else {
                                ActionState::Enabled(action)
                            };
                    }
                    let button = button.render(palette, window);
                    if choice.is_custom() || shared {
                        button
                    } else {
                        let (values, error) = sizing_preview(media, choice, None);
                        let mut detail = format!("Target boundary: {}", values[1]);
                        if let Some(error) = error {
                            detail.push_str(". ");
                            detail.push_str(&error);
                            components::with_tooltip(button, detail, palette)
                        } else {
                            components::with_help_tooltip(button, detail, false, palette)
                        }
                    }
                }),
            ));
        let narrow = shell::content_width(window) < ui_px(480. - 2. * M.inset);
        let mut text_error = None;
        if target.is_custom() {
            if self
                .upscale_controls
                .as_ref()
                .is_none_or(|controls| controls.session != session)
            {
                let (width, height) = target.boundary();
                let values = [width.to_string(), height.to_string()];
                let labels = ["Maximum width (px)", "Maximum height (px)"];
                let inputs = std::array::from_fn(|index| {
                    cx.new(|cx| TextInput::new_labeled(values[index].clone(), labels[index], cx))
                });
                let subscriptions = std::array::from_fn(|index| {
                    cx.subscribe(&inputs[index], move |root, _, change: &Changed, cx| {
                        if !root.can_navigate()
                            || !root.operation_editing_enabled()
                            || !root.core.upscale_context().is_some_and(|(id, _, draft)| {
                                id == session && draft.target().is_custom()
                            })
                        {
                            return;
                        }
                        let Some(controls) = root
                            .upscale_controls
                            .as_mut()
                            .filter(|controls| controls.session == session)
                        else {
                            return;
                        };
                        controls.values[index] = change.0.clone();
                        if let Ok((width, height)) = parse_custom_dimensions(&controls.values) {
                            root.core.set_upscale_boundary(session, width, height);
                        }
                        cx.notify();
                    })
                });
                let observations =
                    std::array::from_fn(|index| cx.observe(&inputs[index], |_, _, cx| cx.notify()));
                self.upscale_controls = Some(UpscaleControls {
                    session,
                    values,
                    inputs,
                    _subscriptions: subscriptions,
                    _observations: observations,
                });
            }
            let controls = self
                .upscale_controls
                .as_ref()
                .expect("custom controls for source");
            text_error = parse_custom_dimensions(&controls.values).err();
            body = body.child(
                div()
                    .flex()
                    .gap(ui_px(M.related))
                    .when(narrow, |row| row.flex_col())
                    .children(
                        ["Maximum width (px)", "Maximum height (px)"]
                            .into_iter()
                            .enumerate()
                            .map(|(index, label)| {
                                let input = controls.inputs[index].clone();
                                input.update(cx, |field, _| {
                                    field.sync(&controls.values[index], enabled, palette)
                                });
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(ui_px(M.tight))
                                    .flex_1()
                                    .min_w_0()
                                    .child(TextRole::Control.apply(div()).child(label))
                                    .child(input)
                            }),
                    ),
            );
        }
        let ([source, boundary, output], message) = if shared {
            let (width, height) = target.boundary();
            let error = text_error.map(str::to_owned).or_else(|| {
                crate::upscale::sizing::validate_target_boundary(target)
                    .err()
                    .map(|error| error.to_string())
            });
            (
                [
                    String::new(),
                    format!("{width} × {height} px"),
                    String::new(),
                ],
                error,
            )
        } else {
            sizing_preview(media, target, text_error)
        };
        let (encoding, ready) = self.upscale_encoding(palette, window, cx, message.is_none());
        let body = body
            .child(
                div()
                    .flex()
                    .gap(ui_px(M.related))
                    .when(narrow, |row| row.flex_col())
                    .children(
                        [
                            ("Source", source),
                            ("Target boundary", boundary),
                            ("Actual output", output),
                        ]
                        .into_iter()
                        .filter(|(label, _)| !shared || *label == "Target boundary")
                        .map(|(label, value)| {
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .gap(ui_px(M.tight))
                                .child(
                                    TextRole::Secondary
                                        .apply(div())
                                        .text_color(rgba(palette.secondary()))
                                        .child(label),
                                )
                                .child(TextRole::Control.apply(div()).child(value))
                        }),
                    ),
            )
            .children(message.map(|message| components::inline_message(message, palette)))
            .child(components::separator(palette))
            .child(encoding)
            .child(components::separator(palette));
        (body, ready)
    }

    fn upscale_encoding(
        &mut self,
        palette: Palette,
        window: &Window,
        cx: &mut Context<Self>,
        sizing_valid: bool,
    ) -> (gpui::Div, bool) {
        use super::{
            dropdown::{Dropdown, Selected},
            text_input::{Changed, TextInput},
            upscale::{
                CODEC_OPTIONS, ENCODER_OPTIONS, EncodingState, configuration_ready,
                encoding_format_error, encoding_state, parse_quality, quality_range,
                recommended_encoder,
            },
        };
        use crate::upscale::model::{EncoderQuality, VideoCodec, VideoEncoderSelection};
        let Some((session, media, draft)) = self.core.upscale_context() else {
            return (div(), false);
        };
        let Some(capabilities) = self.core.discovery.upscale_capabilities() else {
            return (div(), false);
        };
        const CODECS: [VideoCodec; 2] = [VideoCodec::H264, VideoCodec::H265];
        const ENCODERS: [VideoEncoderSelection; 3] = [
            VideoEncoderSelection::Auto,
            VideoEncoderSelection::NvidiaNvenc,
            VideoEncoderSelection::Cpu,
        ];
        let codec = draft.codec();
        let selection = draft.encoder_selection();
        let shared = self.core.shared_defaults_editor().is_some();
        let domain_ready = if shared {
            sizing_valid
        } else {
            configuration_ready(media, draft, capabilities, sizing_valid)
        };
        let state = if shared {
            crate::app::upscale::shared_quality(draft, capabilities)
                .map_or(EncodingState::Checking, EncodingState::Ready)
        } else {
            encoding_state(media, draft, capabilities)
        };
        let format_error = if shared {
            None
        } else {
            encoding_format_error(media, codec, selection, &state)
        };
        let enabled = self.operation_editing_enabled();

        let recommendation = if shared {
            None
        } else {
            recommended_encoder(media, codec, capabilities)
        };
        let codec_index = usize::from(codec == VideoCodec::H265);
        let encoder_index = match selection {
            VideoEncoderSelection::Auto => 0,
            VideoEncoderSelection::NvidiaNvenc => 1,
            VideoEncoderSelection::Cpu => 2,
        };
        if self
            .upscale_encoding_controls
            .as_ref()
            .is_none_or(|controls| controls.session != session)
        {
            let codec = cx.new(|cx| Dropdown::new("Codec", &CODEC_OPTIONS, codec_index, cx));
            let encoder =
                cx.new(|cx| Dropdown::new("Encoder", &ENCODER_OPTIONS, encoder_index, cx));
            let codec_subscription = cx.subscribe(&codec, move |root, _, choice: &Selected, cx| {
                if let Some(&codec) = CODECS.get(choice.0)
                    && root.can_navigate()
                    && root.core.select_upscale_codec(session, codec)
                {
                    cx.notify();
                }
            });
            let encoder_subscription =
                cx.subscribe(&encoder, move |root, _, choice: &Selected, cx| {
                    if let Some(&encoder) = ENCODERS.get(choice.0)
                        && root.can_navigate()
                        && root.core.select_upscale_encoder(session, encoder)
                    {
                        cx.notify();
                    }
                });
            self.upscale_encoding_controls = Some(UpscaleEncodingControls {
                session,
                codec,
                encoder,
                _subscriptions: [codec_subscription, encoder_subscription],
            });
        }
        let controls = self
            .upscale_encoding_controls
            .as_ref()
            .expect("encoding controls initialized");
        let codec_dropdown = controls.codec.clone();
        let encoder_dropdown = controls.encoder.clone();
        codec_dropdown.update(cx, |dropdown, cx| {
            dropdown.sync(codec_index, enabled, palette, cx)
        });
        encoder_dropdown.update(cx, |dropdown, cx| {
            dropdown.sync(encoder_index, enabled, palette, cx)
        });

        let mut quality = div()
            .flex()
            .items_center()
            .gap(ui_px(M.compact))
            .min_h(ui_px(M.compact_height));
        let mut quality_error = None;
        let mut quality_label = div()
            .flex()
            .items_center()
            .gap(ui_px(M.compact))
            .child(TextRole::Control.apply(div()).child("Quality"));
        if let EncodingState::Ready(encoder) = &state {
            let backend = encoder.backend;
            let (unit, min, max) = quality_range(backend);
            let value = match encoder.quality {
                EncoderQuality::Cpu(value) => value.value(),
                EncoderQuality::NvidiaNvenc(value) => value.value(),
            };
            if self.upscale_quality.as_ref().is_none_or(|field| {
                field.session != session || field.codec != codec || field.backend != backend
            }) {
                let value = value.to_string();
                let label = format!("Quality ({unit}, {min} to {max})");
                let input = cx.new(|cx| TextInput::new_labeled(value.clone(), &label, cx));
                let subscription = cx.subscribe(&input, move |root, _, change: &Changed, cx| {
                    if !root.can_navigate()
                        || !root.operation_editing_enabled()
                        || !root
                            .core
                            .upscale_context()
                            .is_some_and(|(id, _, draft)| id == session && draft.codec() == codec)
                    {
                        return;
                    }
                    let Some(field) = root.upscale_quality.as_mut().filter(|field| {
                        field.session == session && field.codec == codec && field.backend == backend
                    }) else {
                        return;
                    };
                    field.value = change.0.clone();
                    if let Some(value) = parse_quality(backend, &change.0) {
                        root.core.set_upscale_quality(session, codec, value);
                    }
                    cx.notify();
                });
                let observation = cx.observe(&input, |_, _, cx| cx.notify());
                self.upscale_quality = Some(UpscaleQualityControl {
                    session,
                    codec,
                    backend,
                    value,
                    input,
                    _subscription: subscription,
                    _observation: observation,
                });
            }
            let field = self
                .upscale_quality
                .as_ref()
                .expect("quality control initialized");
            if parse_quality(backend, &field.value).is_none() {
                quality_error = Some(format!("Enter a whole number from {min} to {max}."));
            }
            field
                .input
                .update(cx, |input, _| input.sync(&field.value, enabled, palette));
            quality_label = quality_label.child(components::with_help_tooltip(
                div().id("upscale-quality-range").child(
                    TextRole::Secondary
                        .apply(div())
                        .text_color(rgba(palette.secondary()))
                        .child(format!("({min}–{max})")),
                ),
                "Lower values favor quality and generally produce larger files.",
                false,
                palette,
            ));
            quality = quality
                .child(div().w(ui_px(70.)).child(field.input.clone()))
                .child(
                    TextRole::Control
                        .apply(div())
                        .w(ui_px(30.).max(components::text_width(
                            window.text_system(),
                            TextRole::Control,
                            unit,
                        )))
                        .text_color(rgba(palette.secondary()))
                        .child(unit),
                );
        } else {
            self.upscale_quality = None;
            quality = quality.child(
                TextRole::Secondary
                    .apply(div())
                    .text_color(rgba(palette.secondary()))
                    .child("Unavailable"),
            );
        }
        let encoder_label = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(ui_px(M.compact))
            .min_w_0()
            .child(TextRole::Control.apply(div()).child("Encoder"))
            .children(recommendation.map(|backend| {
                TextRole::Secondary
                    .apply(div())
                    .text_color(rgba(palette.secondary()))
                    .child(format!("Recommended: {backend}"))
            }))
            .when(self.core.discovery.is_pending(), |label| {
                label.child(
                    components::spinner("upscale-encoder-check", "Checking encoders", palette)
                        .flex_shrink_0(),
                )
            });
        let row = || {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(ui_px(M.compact))
                .min_h(ui_px(M.compact_height))
                .flex_wrap()
        };
        let ready = domain_ready && quality_error.is_none();
        let body = div()
            .flex()
            .flex_col()
            .gap(ui_px(M.compact))
            .w_full()
            .min_w_0()
            .child(components::section_header("Encoding", []))
            .child(
                row()
                    .child(TextRole::Control.apply(div()).child("Codec"))
                    .child(codec_dropdown),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .gap(ui_px(M.rule))
                    .child(row().child(encoder_label).child(encoder_dropdown))
                    .children(match state {
                        EncodingState::Unavailable(reason) => Some(components::inline_message(
                            format!("NVIDIA NVENC is unavailable: {reason}"),
                            palette,
                        )),
                        _ => None,
                    }),
            )
            .child(row().child(quality_label).child(quality))
            .children(quality_error.map(|message| components::inline_message(message, palette)))
            .children(format_error.map(|message| components::inline_message(message, palette)));
        (body, ready)
    }

    fn arm_frame_deadline(&mut self, deadline: Option<Instant>, cx: &mut Context<Self>) {
        let now = Instant::now();
        if deadline.is_some_and(|deadline| {
            deadline > now
                && self
                    .frame_deadline
                    .as_ref()
                    .is_some_and(|(existing, _)| *existing == deadline)
        }) {
            return;
        }
        self.frame_deadline = deadline.and_then(|deadline| {
            if deadline <= now {
                background::notify(&self.wake);
                return None;
            }
            let timer = cx
                .background_executor()
                .timer(deadline.saturating_duration_since(now));
            let wake = self.wake.clone();
            Some((
                deadline,
                cx.spawn(async move |_, _| {
                    timer.await;
                    background::notify(&wake);
                }),
            ))
        });
    }

    fn resume_frame_position(&mut self, cx: &mut Context<Self>) {
        if self.core.frame_context().is_none() {
            self.frame_controls = None;
            self.frame_deadline = None;
            return;
        }
        if let Some(deadline) = self.core.resume_frame_position(Instant::now()) {
            self.arm_frame_deadline(Some(deadline), cx);
        }
    }

    fn frame_form(
        &mut self,
        palette: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        use super::{
            dropdown::{Dropdown, Selected},
            frame_capture::{format_duration, parse_custom_step, scrubber_maximum},
            frame_position::{Scrubbed, Scrubber},
            text_input::{Changed, Settled, TextInput},
        };
        use crate::{
            app::frame_capture::PositionSettle,
            frame_capture::{
                frame_index::{FrameDirection, FrameStep},
                model::FramePosition,
            },
        };
        let Some((media, editor)) = self.core.frame_context() else {
            return div();
        };
        let Some(video) = media.video_streams.first() else {
            return components::centered_state(
                components::StateIcon::Unavailable,
                "No video track",
                "Choose a source with a video track to capture a frame.",
                None,
                palette,
            );
        };
        let session = editor.session_id;
        let text = editor.timestamp_text().to_owned();
        let duration = media.duration;
        let value = editor
            .displayed_position()
            .display_timestamp()
            .milliseconds();
        let valid = editor.valid_position(media).is_some();
        let feedback = if valid {
            None
        } else {
            Some(
                match text.parse::<crate::frame_capture::model::FrameTimestamp>() {
                    Ok(timestamp) => crate::frame_capture::validation::validate_frame_position(
                        FramePosition::from(timestamp),
                        duration,
                    )
                    .err()
                    .map(|error| error.to_string())
                    .unwrap_or_else(|| {
                        "The selected frame is outside the source duration.".to_owned()
                    }),
                    Err(error) => error.to_string(),
                },
            )
        };
        let (width, height) = (
            video.width.unwrap_or(640).max(1),
            video.height.unwrap_or(360).max(1),
        );
        let enabled = self.can_navigate() && !self.core.source_workspace_is_inspecting();
        let stepping = editor.pending_step.is_some();
        let playing = self.core.frame_work.playback_active();
        let playback_error = editor.playback_error.clone();
        let step_error = editor.step_error.as_ref().map(ToString::to_string);
        const STEPS: [FrameStep; 4] = [
            FrameStep::One,
            FrameStep::Two,
            FrameStep::Five,
            FrameStep::Ten,
        ];
        const STEP_LABELS: [&str; 5] = ["1 frame", "2 frames", "5 frames", "10 frames", "Custom"];
        use components::IconRole;
        let step = editor.selection.step();
        let step_index = STEPS.iter().position(|&choice| choice == step).unwrap_or(4);
        let custom_selected = step_index == 4;
        let custom_text = self
            .frame_controls
            .as_ref()
            .filter(|controls| controls.session == session)
            .map(|controls| controls.custom_text.clone())
            .unwrap_or_else(|| step.count().to_string());
        let custom_valid = !custom_selected || parse_custom_step(&custom_text) == Some(step);
        let tools_ready = self.core.discovery.ready().is_some();
        let step_buttons = [
            (
                "frame-previous-quick",
                Command::PreviousFrames,
                IconRole::JumpBackward,
                FrameDirection::Previous,
                step.tenfold(),
            ),
            (
                "frame-previous",
                Command::PreviousFrame,
                IconRole::Previous,
                FrameDirection::Previous,
                Some(step),
            ),
            (
                "frame-next",
                Command::NextFrame,
                IconRole::Next,
                FrameDirection::Next,
                Some(step),
            ),
            (
                "frame-next-quick",
                Command::NextFrames,
                IconRole::JumpForward,
                FrameDirection::Next,
                step.tenfold(),
            ),
        ]
        .map(|(id, command, icon, direction, amount)| {
            let count = amount.map_or(0, FrameStep::count);
            let description = format!(
                "{} {count} {}",
                match direction {
                    FrameDirection::Previous => "Back",
                    FrameDirection::Next => "Forward",
                },
                if count == 1 { "frame" } else { "frames" }
            );
            let reason = if !enabled || !tools_ready || amount.is_none() {
                Some("Frame navigation unavailable")
            } else if !custom_valid {
                Some("Enter a valid custom step")
            } else if !valid {
                Some("Enter a valid timestamp first")
            } else if editor.source_identity.is_none() {
                Some("Source identity unavailable")
            } else if !amount.is_some_and(|amount| editor.can_step(media, direction, amount)) {
                Some(if stepping {
                    "Too many pending jumps"
                } else {
                    match direction {
                        FrameDirection::Previous => "Not enough previous frames",
                        FrameDirection::Next => "Not enough following frames",
                    }
                })
            } else {
                None
            };
            let tooltip = reason.map_or_else(
                || description.clone(),
                |reason| format!("{description}: {reason}"),
            );
            let mut button = Button::new(id, &tooltip, Tone::Standard);
            if let Some(amount) = amount.filter(|_| reason.is_none()) {
                button.state =
                    ActionState::Enabled(self.shortcut_click(command, cx, move |root, _, cx| {
                        if !root.can_navigate()
                            || !root.frame_position_committed(session, cx)
                            || !root.frame_step_matches(session, step, cx)
                        {
                            return;
                        }
                        let wake = root.wake.clone();
                        if root.core.request_frame_step(
                            session,
                            direction,
                            amount,
                            Instant::now(),
                            move || background::notify(&wake),
                        ) {
                            background::notify(&root.wake);
                            cx.notify();
                        }
                    }));
            }
            button
                .render_icon(icon, palette, window)
                .aria_label(description)
                .aria_description(tooltip)
        });
        let [previous_quick, previous, next, next_quick] = step_buttons;
        if self
            .frame_controls
            .as_ref()
            .is_none_or(|controls| controls.session != session)
        {
            let input = cx.new(|cx| TextInput::new_timestamp(text.clone(), window, cx));
            let scrubber = cx.new(|cx| Scrubber::new(window, cx));
            let step = cx.new(|cx| Dropdown::new("Frame step", &STEP_LABELS, step_index, cx));
            let custom_step = cx.new(|cx| {
                TextInput::new_labeled(custom_text.clone(), "Custom frame step (1–100)", cx)
            });
            let step_changed = cx.subscribe(&step, move |root, _, choice: &Selected, cx| {
                let next = STEPS.get(choice.0).copied().or_else(|| {
                    (choice.0 == 4).then(|| {
                        root.frame_controls
                            .as_ref()
                            .and_then(|controls| parse_custom_step(&controls.custom_text))
                            .unwrap_or_else(|| FrameStep::custom(1).expect("valid default step"))
                    })
                });
                if let Some(next) = next
                    && root.can_navigate()
                    && root.core.select_frame_step(session, next)
                {
                    if matches!(next, FrameStep::Custom(_))
                        && let Some(controls) = root
                            .frame_controls
                            .as_mut()
                            .filter(|controls| controls.session == session)
                    {
                        controls.custom_text = next.count().to_string();
                    }
                    cx.notify();
                }
            });
            let custom_changed =
                cx.subscribe(&custom_step, move |root, _, change: &Changed, cx| {
                    if !root.can_navigate()
                        || !root.core.frame_context().is_some_and(|(_, editor)| {
                            editor.session_id == session
                                && matches!(editor.selection.step(), FrameStep::Custom(_))
                                && editor.pending_step.is_none()
                        })
                    {
                        return;
                    }
                    if let Some(controls) = root
                        .frame_controls
                        .as_mut()
                        .filter(|controls| controls.session == session)
                    {
                        controls.custom_text = change.0.clone();
                    }
                    if let Some(step) = parse_custom_step(&change.0) {
                        root.core.select_frame_step(session, step);
                    }
                    cx.notify();
                });
            let custom_observation = cx.observe(&custom_step, |_, _, cx| cx.notify());
            let changed = cx.subscribe(&input, move |root, _, change: &Changed, cx| {
                if root.can_navigate()
                    && root
                        .core
                        .frame_context()
                        .is_some_and(|(_, editor)| editor.session_id == session)
                {
                    let deadline = root.core.edit_frame_position(
                        session,
                        Some(change.0.clone()),
                        None,
                        PositionSettle::Debounced,
                        Instant::now(),
                    );
                    root.arm_frame_deadline(deadline, cx);
                    cx.notify();
                }
            });
            let settled = cx.subscribe(&input, move |root, _, _: &Settled, cx| {
                if root.can_navigate()
                    && root
                        .core
                        .frame_context()
                        .is_some_and(|(_, editor)| editor.session_id == session)
                {
                    let deadline = root.core.edit_frame_position(
                        session,
                        None,
                        None,
                        PositionSettle::Immediate,
                        Instant::now(),
                    );
                    root.arm_frame_deadline(deadline, cx);
                    cx.notify();
                }
            });
            let scrubbed = cx.subscribe(&scrubber, move |root, _, change: &Scrubbed, cx| {
                if root.can_navigate()
                    && root
                        .core
                        .frame_context()
                        .is_some_and(|(_, editor)| editor.session_id == session)
                {
                    let deadline = root.core.edit_frame_position(
                        session,
                        None,
                        Some(change.0),
                        change.1,
                        Instant::now(),
                    );
                    root.arm_frame_deadline(deadline, cx);
                    cx.notify();
                }
            });
            let observation = cx.observe(&input, |_, _, cx| cx.notify());
            self.frame_controls = Some(FramePositionControls {
                session,
                input,
                scrubber,
                step,
                custom_step,
                custom_text,
                _subscriptions: [
                    changed,
                    settled,
                    scrubbed,
                    step_changed,
                    observation,
                    custom_changed,
                    custom_observation,
                ],
            });
        }
        let controls = self
            .frame_controls
            .as_ref()
            .expect("frame controls initialized");
        controls.input.update(cx, |input, _| {
            input.sync(&text, enabled && !playing, palette)
        });
        controls.step.update(cx, |dropdown, cx| {
            dropdown.sync(step_index, enabled && tools_ready && !stepping, palette, cx)
        });
        controls.custom_step.update(cx, |input, _| {
            input.sync(
                &controls.custom_text,
                enabled && tools_ready && !stepping && custom_selected,
                palette,
            )
        });
        let playback_label = if playing {
            "Pause playback"
        } else if self.core.frame_playback_allowed(session)
            && enabled
            && self.frame_position_committed(session, cx)
        {
            "Play from selected frame"
        } else if stepping {
            "Play: wait for frame navigation"
        } else if !valid {
            "Play: enter a valid timestamp first"
        } else {
            "Play: playback unavailable"
        };
        let mut play = Button::new("frame-play", playback_label, Tone::Standard);
        if enabled
            && (playing
                || (self.core.frame_playback_allowed(session)
                    && self.frame_position_committed(session, cx)))
        {
            play.state = ActionState::Enabled(self.shortcut_click(
                Command::PlayPause,
                cx,
                move |root, _, cx| {
                    if root.can_navigate()
                        && (root.core.frame_work.playback_active()
                            || root.frame_position_committed(session, cx))
                    {
                        let wake = root.wake.clone();
                        if root
                            .core
                            .toggle_frame_playback(session, Instant::now(), move || {
                                background::notify(&wake)
                            })
                        {
                            background::notify(&root.wake);
                            cx.notify();
                        }
                    }
                },
            ));
        }
        let play = play.render_icon(
            if playing {
                IconRole::Pause
            } else {
                IconRole::Play
            },
            palette,
            window,
        );
        let maximum = duration.and_then(scrubber_maximum).unwrap_or(0);
        controls.scrubber.update(cx, |scrubber, _| {
            scrubber.sync(value, maximum, enabled, palette)
        });
        // Reserve source geometry independently of the accepted image dimensions.
        let preview_width = (f32::from(shell::content_width(window)) / super::design::zoom_scale()
            - M.related)
            .max(1.);
        let preview_size =
            super::layout::live_preview_size(preview_width, [width as usize, height as usize]);
        let busy = if self.core.frame_work.copy_active() {
            Some(
                if editor.copy_status == crate::app::frame_capture::FrameCopyStatus::Copying {
                    "Copying frame"
                } else {
                    "Finishing clipboard work"
                },
            )
        } else if editor.preview.retained_image().is_none() && stepping {
            Some("Seeking frame")
        } else if editor.preview.retained_image().is_none() && playing {
            Some("Starting playback")
        } else if super::frame_preview::loading(&editor.preview) {
            Some("Seeking frame")
        } else {
            None
        };
        let [minimum_width, minimum_height] = super::layout::FRAME_PREVIEW_MIN_STAGE_SIZE;
        let preview = self.frame_preview.render(
            &editor.preview,
            editor.valid_position(media),
            [
                preview_size.x.max(minimum_width).min(preview_width),
                preview_size.y.max(minimum_height),
            ],
            super::frame_preview::view::PreviewOverlay {
                dimensions: video.width.zip(video.height),
                busy,
            },
            palette,
        );
        // Equal flexible side columns center transport controls at wide widths. At narrow
        // widths the three groups reflow as separate rows instead of clipping the timestamp.
        let transport_width = preview_width.min(super::layout::FRAME_TRANSPORT_MAX_WIDTH);
        let timestamp_width = ui_px(super::layout::FRAME_POSITION_EDITOR_WIDTH).max(
            components::text_width(window.text_system(), TextRole::Control, "00:00:00.000")
                + ui_px(2. * (M.compact + M.rule)),
        );
        let duration_label = duration.map_or_else(
            || "Duration unknown".to_owned(),
            |duration| format!("/ {}", format_duration(duration)),
        );
        let time_width = timestamp_width
            + ui_px(M.compact)
            + components::text_width(window.text_system(), TextRole::Control, &duration_label);
        let control_height = components::control_height();
        let mut step_button = Button::new(
            "measure-frame-step",
            STEP_LABELS[step_index],
            Tone::Standard,
        );
        step_button.alternate_labels = &STEP_LABELS;
        let step_width = step_button.measured_width(window)
            + ui_px(M.icon_size + M.tight)
            + components::text_width(window.text_system(), TextRole::Secondary, "Step")
            + ui_px(M.compact)
            + if custom_selected {
                ui_px(64. + M.compact)
            } else {
                ui_px(0.)
            };
        let wide = transport_width >= super::layout::FRAME_TRANSPORT_INLINE_MIN_WIDTH
            && ui_px(transport_width)
                >= 2. * time_width.max(step_width) + 5. * control_height + ui_px(6. * M.compact);
        let time = div()
            .flex()
            .when(!wide, |row| row.flex_wrap().justify_center().max_w_full())
            .items_center()
            .gap(ui_px(M.compact))
            .flex_shrink_0()
            .when(wide, |row| row.flex_1().min_w_0())
            .child(
                div()
                    .w(timestamp_width)
                    .flex_shrink_0()
                    .child(controls.input.clone()),
            )
            .child(
                TextRole::Control
                    .apply(div())
                    .text_color(rgba(palette.secondary()))
                    .whitespace_nowrap()
                    .child(duration_label),
            );
        let transport = div()
            .flex()
            .when(!wide, |row| row.flex_wrap().max_w_full())
            .items_center()
            .justify_center()
            .gap(ui_px(M.compact))
            .flex_shrink_0()
            .child(previous_quick)
            .child(previous)
            .child(play)
            .child(next)
            .child(next_quick);
        let selector = div()
            .flex()
            .items_center()
            .justify_end()
            .gap(ui_px(M.compact))
            .flex_shrink_0()
            .when(!wide, |row| row.flex_wrap().justify_center().max_w_full())
            .when(wide, |row| row.flex_1().min_w_0())
            .child(
                TextRole::Secondary
                    .apply(div())
                    .text_color(rgba(palette.secondary()))
                    .child("Step"),
            )
            .child(controls.step.clone())
            .children(custom_selected.then(|| {
                div()
                    .w(ui_px(64.))
                    .flex_shrink_0()
                    .child(controls.custom_step.clone())
            }));
        div()
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .gap(ui_px(M.related))
            .child(preview)
            .child(
                div().flex().justify_center().w_full().child(
                    div()
                        .w_full()
                        .max_w(ui_px(super::layout::FRAME_TRANSPORT_MAX_WIDTH))
                        .flex()
                        .flex_col()
                        .gap(ui_px(M.compact))
                        .children((maximum > 0).then(|| controls.scrubber.clone()))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .when(!wide, |row| row.flex_col().justify_center())
                                .gap(ui_px(M.compact))
                                .child(time)
                                .child(transport)
                                .child(selector),
                        ),
                ),
            )
            .children(feedback.map(|message| components::inline_message(message, palette)))
            .children((!custom_valid).then(|| {
                components::inline_message(
                    "Enter a whole-number step from 1 to 100 frames.",
                    palette,
                )
            }))
            .children(playback_error.map(|error| {
                components::inline_message(format!("Playback stopped: {error}"), palette)
            }))
            .children(step_error.map(|error| {
                components::inline_message(
                    format!("Could not step: {error}. Try a smaller step or seek manually."),
                    palette,
                )
            }))
            .child(components::separator(palette))
    }

    fn frame_step_matches(
        &self,
        session: u64,
        expected: crate::frame_capture::frame_index::FrameStep,
        cx: &App,
    ) -> bool {
        use crate::frame_capture::frame_index::FrameStep;
        self.core.frame_context().is_some_and(|(_, editor)| {
            editor.session_id == session && editor.selection.step() == expected
        }) && self.frame_controls.as_ref().is_some_and(|controls| {
            controls.session == session
                && (!matches!(expected, FrameStep::Custom(_))
                    || (!controls.custom_step.read(cx).composing()
                        && super::frame_capture::parse_custom_step(&controls.custom_text)
                            == Some(expected)))
        })
    }

    fn operation_format_control(
        &mut self,
        operation: Operation,
        session: u64,
        format_index: usize,
        enabled: bool,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        use super::dropdown::{Dropdown, Selected};
        let labels: &'static [&'static str] = match operation {
            Operation::AudioExtract => &super::audio_extract::FORMAT_OPTIONS,
            Operation::FrameCapture => &["PNG", "JPEG"],
            Operation::Remux | Operation::AudioMix => &["MP4", "MKV"],
            Operation::VideoUpscale => return None,
        };
        if self
            .format_control
            .as_ref()
            .is_none_or(|control| control.session != session || control.operation != operation)
        {
            let format = cx.new(|cx| Dropdown::new("Output format", labels, format_index, cx));
            let format_subscription =
                cx.subscribe(&format, move |root, _, change: &Selected, cx| {
                    if !root.can_navigate()
                        || !root.operation_editing_enabled()
                        || root.operation_session(operation) != Some(session)
                        || root.output_composing(session, cx)
                    {
                        return;
                    }
                    if operation == Operation::AudioExtract {
                        if let Some(&format) = super::audio_extract::FORMATS.get(change.0)
                            && let Some((_, draft)) = root.core.audio_extract_draft_mut(session)
                        {
                            draft.set_format(format);
                            cx.notify();
                        }
                        return;
                    }
                    if operation == Operation::FrameCapture {
                        if let Some(&format) = FRAME_FORMATS.get(change.0)
                            && let Some(draft) = root.core.frame_draft_mut(session)
                        {
                            draft.set_format(format);
                            cx.notify();
                        }
                        return;
                    }
                    let Some(&container) = REMUX_FORMATS.get(change.0) else {
                        return;
                    };
                    match operation {
                        Operation::Remux => {
                            if let Some(draft) = root.core.remux_draft_mut(session) {
                                draft.set_container(container);
                            }
                        }
                        Operation::AudioMix => {
                            root.core.edit_audio_mix(
                                session,
                                crate::app::audio_mix::MixerAction::Container(if change.0 == 0 {
                                    crate::audio_mix::model::OutputContainer::Mp4
                                } else {
                                    crate::audio_mix::model::OutputContainer::Mkv
                                }),
                            );
                        }
                        _ => return,
                    }
                    cx.notify();
                });
            self.format_control = Some(FormatControl {
                session,
                operation,
                input: format,
                _subscription: format_subscription,
            });
        }
        let format = self.format_control.as_ref()?.input.clone();
        format.update(cx, |format, cx| {
            format.sync(format_index, enabled, palette, cx)
        });
        Some(div().flex_shrink_0().child(format))
    }

    fn finish_batch_edit(&mut self, apply: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_navigate() {
            return;
        }
        let Some(target) = self.core.active_batch_editor().map(|edit| edit.target) else {
            return;
        };
        if !apply && self.core.queue_bulk_edit_dirty() {
            self.request_bulk_edit_confirmation(BulkEditConfirmation::Discard, window, cx);
            return;
        }
        if apply && self.core.queue_bulk_edit_requires_confirmation() {
            self.request_bulk_edit_confirmation(BulkEditConfirmation::ReplaceOverrides, window, cx);
            return;
        }
        let done = if apply {
            self.core.save_batch_edit()
        } else {
            self.core.finish_batch_edit()
        };
        if done {
            self.restore_batch_focus(target, window, cx);
        }
        cx.notify();
    }

    fn restore_batch_focus(
        &mut self,
        target: crate::app::batch::BatchEditTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.invalidate_drag();
        self.resume_frame_position(cx);
        let focus = match target {
            crate::app::batch::BatchEditTarget::Defaults => &self.batch_defaults_focus,
            crate::app::batch::BatchEditTarget::Item(id) => {
                self.batch_item_focus.get(&id).unwrap_or(&self.focus)
            }
            crate::app::batch::BatchEditTarget::QueueBulk(operation) => {
                let index = Operation::ALL
                    .iter()
                    .position(|candidate| *candidate == operation)
                    .expect("queue bulk operation is supported");
                &self.queue_bulk_focus[index]
            }
        };
        window.focus(focus, cx);
    }

    fn request_bulk_edit_confirmation(
        &mut self,
        confirmation: BulkEditConfirmation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.bulk_edit_confirmation.is_some() {
            return;
        }
        self.invalidate_drag();
        self.previous_focus = window.focused(cx);
        self.bulk_edit_confirmation = Some(confirmation);
        self.confirmation_modal.focus_cancel(window, cx);
        cx.notify();
    }

    fn resolve_bulk_edit_confirmation(
        &mut self,
        confirmed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(confirmation) = self.bulk_edit_confirmation.take() else {
            return;
        };
        let operation = self
            .core
            .queue_bulk_edit_summary()
            .map(|summary| summary.operation);
        let done = if confirmed {
            match confirmation {
                BulkEditConfirmation::Discard => self.core.discard_queue_bulk_edit(),
                BulkEditConfirmation::ReplaceOverrides => {
                    self.core.confirm_queue_bulk_override_replacement()
                        && self.core.save_batch_edit()
                }
            }
        } else {
            if confirmation == BulkEditConfirmation::ReplaceOverrides {
                self.core.set_queue_bulk_replace_overrides(false);
            }
            false
        };
        let previous = self.previous_focus.take();
        let focus = if done {
            operation
                .and_then(|operation| {
                    Operation::ALL
                        .iter()
                        .position(|candidate| *candidate == operation)
                })
                .map(|index| self.queue_bulk_focus[index].clone())
                .unwrap_or_else(|| self.queue_back_focus.clone())
        } else {
            previous.unwrap_or_else(|| self.focus.clone())
        };
        window.focus(&focus, cx);
        cx.notify();
    }

    fn bulk_edit_confirmation_view(
        &self,
        palette: Palette,
        window: &Window,
        cx: &Context<Self>,
    ) -> gpui::Deferred {
        let confirmation = self
            .bulk_edit_confirmation
            .expect("bulk edit confirmation is visible");
        let summary = self.core.queue_bulk_edit_summary();
        let (title, message, keep_label, confirm_label) = match confirmation {
            BulkEditConfirmation::Discard => {
                let total = summary.map_or(0, |summary| summary.total);
                let withdrawn = summary.map_or(0, |summary| summary.withdrawn);
                let message = if withdrawn > 0 {
                    format!(
                        "Discard unapplied shared settings for {total} files? {withdrawn} waiting jobs will remain in Next start."
                    )
                } else {
                    format!(
                        "Discard unapplied shared settings for {total} files? Queue entries remain unchanged."
                    )
                };
                (
                    "Discard bulk changes?",
                    message,
                    "Keep editing",
                    "Discard changes",
                )
            }
            BulkEditConfirmation::ReplaceOverrides => (
                "Replace custom settings?",
                format!(
                    "Replace individually configured settings on {} files? Their per-file settings will be lost.",
                    summary.map_or(0, |summary| summary.overridden)
                ),
                "Keep custom settings",
                "Replace settings",
            ),
        };
        let mut keep = Button::new("bulk-confirm-keep", keep_label, Tone::Standard);
        keep.state = ActionState::Enabled(Box::new(cx.listener(|root, _, window, cx| {
            root.resolve_bulk_edit_confirmation(false, window, cx);
        })));
        let mut confirm = Button::new("bulk-confirm-action", confirm_label, Tone::Destructive);
        confirm.state = ActionState::Enabled(Box::new(cx.listener(|root, _, window, cx| {
            root.resolve_bulk_edit_confirmation(true, window, cx);
        })));
        self.confirmation_modal
            .render(title, &message, keep, confirm, palette, window)
    }

    fn shared_defaults_ready(&self, session: u64, cx: &App) -> bool {
        let Some(edit) = self
            .core
            .shared_defaults_editor()
            .filter(|edit| edit.session_id == session)
        else {
            return false;
        };
        if crate::app::batch::batch_defaults_from_editor(edit).is_none() {
            return false;
        }
        match edit.active_operation {
            Operation::VideoUpscale => self.upscale_fields_valid(session, cx),
            Operation::FrameCapture => self
                .shared_timestamp
                .as_ref()
                .is_some_and(|field| field.session == session && !field.input.read(cx).composing()),
            Operation::AudioMix => self.mixer_controls.as_ref().is_some_and(|controls| {
                controls.session == session
                    && controls
                        .shared_gain
                        .as_ref()
                        .is_some_and(|(input, _)| !input.read(cx).composing())
                    && (!edit.audio_mix.normalization_enabled()
                        || controls
                            .targets
                            .iter()
                            .all(|(input, _)| !input.read(cx).composing()))
            }),
            _ => true,
        }
    }

    fn shared_defaults_form(
        &mut self,
        palette: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (gpui::Div, gpui::Div) {
        use super::text_input::{Changed, TextInput};
        let Some(edit) = self.core.shared_defaults_editor() else {
            return (div(), div());
        };
        let bulk_summary = self.core.queue_bulk_edit_summary();
        let session = edit.session_id;
        let operation = edit.active_operation;
        let enabled = self.can_navigate();
        let format_index = match operation {
            Operation::AudioMix => usize::from(
                edit.audio_mix.container() == crate::audio_mix::model::OutputContainer::Mkv,
            ),
            Operation::Remux => usize::from(edit.remux.container() == MediaContainer::Matroska),
            Operation::AudioExtract => super::audio_extract::FORMATS
                .iter()
                .position(|format| *format == edit.audio_extract.format())
                .expect("supported format"),
            Operation::FrameCapture => usize::from(edit.frame_capture.format() == FRAME_FORMATS[1]),
            Operation::VideoUpscale => 0,
        };
        let timestamp = edit.frame_capture.timestamp_text().to_owned();
        let mut body = div().flex().flex_col().gap(ui_px(M.related)).w_full();
        let mut ready = true;
        if let Some(summary) = bulk_summary {
            let applied = if summary.replace_overrides {
                summary.total
            } else {
                summary.total.saturating_sub(summary.overridden)
            };
            let scope = if summary.overridden > 0 && !summary.replace_overrides {
                format!(
                    "{applied} of {} compatible files · {} custom settings preserved · {} moved to Next start · New imports excluded",
                    summary.total, summary.overridden, summary.withdrawn
                )
            } else if summary.overridden > 0 {
                format!(
                    "All {} compatible files · {} custom settings will be replaced · {} moved to Next start · New imports excluded",
                    summary.total, summary.overridden, summary.withdrawn
                )
            } else {
                format!(
                    "{} compatible files captured · {} moved to Next start · New imports and incompatible files excluded",
                    summary.total, summary.withdrawn
                )
            };
            body = body.child(TextRole::Secondary.apply(div().w_full()).child(scope));
            if summary.overridden > 0 {
                let replace = summary.replace_overrides;
                let mut preserve = Button::new(
                    "preserve-bulk-overrides",
                    "Preserve custom settings",
                    Tone::Standard,
                );
                let click = cx.listener(move |root, _, _, cx| {
                    if root.can_navigate() && root.core.set_queue_bulk_replace_overrides(!replace) {
                        cx.notify();
                    }
                });
                preserve.state = if replace {
                    ActionState::Enabled(Box::new(click))
                } else {
                    ActionState::Selected(Box::new(click))
                };
                body = body.child(components::section_header(
                    "Per-file settings",
                    [preserve
                        .render(palette, window)
                        .aria_description(if replace {
                            "Custom per-file settings will be replaced when Apply is confirmed."
                        } else {
                            "Preserve settings configured individually in each source workspace."
                        })],
                ));
                if applied == 0 {
                    body = body.child(components::inline_message(
                        "All selected files have custom settings. Turn off Preserve custom settings to replace them.",
                        palette,
                    ));
                }
            }
        }
        if let Some(error) = edit.error.as_ref() {
            body = body.child(components::inline_message(error.message(), palette));
        }
        match operation {
            Operation::AudioMix => {
                body = body
                    .child(self.shared_mix_track_defaults(palette, window, cx))
                    .child(components::separator(palette))
                    .child(self.mixer_normalization(palette, window, cx))
                    .child(components::separator(palette));
            }
            Operation::AudioExtract => {
                body = body
                    .child(self.shared_extract_track_defaults(palette, window, cx))
                    .child(components::separator(palette));
            }
            Operation::VideoUpscale => {
                let (form, valid) = self.upscale_form(palette, window, cx);
                body = body.child(form);
                ready = valid;
            }
            Operation::FrameCapture => {
                if self
                    .shared_timestamp
                    .as_ref()
                    .is_none_or(|field| field.session != session)
                {
                    let input = cx.new(|cx| {
                        TextInput::new_labeled(timestamp.clone(), "Timestamp (HH:MM:SS.mmm)", cx)
                    });
                    let subscription =
                        cx.subscribe(&input, move |root, _, change: &Changed, cx| {
                            if root.can_navigate()
                                && let Some(edit) = root.core.shared_defaults_editor_mut(session)
                            {
                                edit.frame_capture
                                    .selection
                                    .set_timestamp_text(&edit.media, change.0.clone());
                                cx.notify();
                            }
                        });
                    let observation = cx.observe(&input, |_, _, cx| cx.notify());
                    self.shared_timestamp = Some(SharedTimestampControl {
                        session,
                        input,
                        _subscription: subscription,
                        _observation: observation,
                    });
                }
                let field = self.shared_timestamp.as_ref().expect("timestamp control");
                field
                    .input
                    .update(cx, |input, _| input.sync(&timestamp, enabled, palette));
                let feedback =
                    match timestamp.parse::<crate::frame_capture::model::FrameTimestamp>() {
                        Ok(value) => {
                            crate::frame_capture::validation::validate_frame_timestamp(value, None)
                                .err()
                                .map(|error| error.to_string())
                        }
                        Err(error) => Some(error.to_string()),
                    };
                body = body
                    .child(components::section_header("Timestamp (HH:MM:SS.mmm)", []))
                    .child(div().w_full().child(field.input.clone()))
                    .children(feedback.map(|text| components::inline_message(text, palette)))
                    .child(components::separator(palette));
            }
            _ => {}
        }
        if let Some(format) =
            self.operation_format_control(operation, session, format_index, enabled, palette, cx)
        {
            let label = if matches!(operation, Operation::AudioMix | Operation::Remux) {
                "Container"
            } else {
                "Format"
            };
            body = body
                .child(components::section_header(label, []))
                .child(format);
        }
        let mut cancel = Button::new(
            "cancel-batch-defaults",
            super::CANCEL_BATCH_EDIT_LABEL,
            Tone::Standard,
        );
        let apply_label = bulk_summary.map_or_else(
            || super::APPLY_BATCH_DEFAULTS_LABEL.to_owned(),
            |summary| {
                let count = if summary.replace_overrides {
                    summary.total
                } else {
                    summary.total.saturating_sub(summary.overridden)
                };
                format!("Apply to {count} files")
            },
        );
        let mut apply = Button::new("apply-batch-defaults", &apply_label, Tone::Primary);
        if enabled {
            cancel.state = ActionState::Enabled(Box::new(
                cx.listener(|root, _, window, cx| root.finish_batch_edit(false, window, cx)),
            ));
            let bulk_has_targets = bulk_summary.is_none_or(|summary| {
                summary.replace_overrides || summary.total > summary.overridden
            });
            if ready && bulk_has_targets && self.shared_defaults_ready(session, cx) {
                apply.state =
                    ActionState::Enabled(Box::new(cx.listener(move |root, _, window, cx| {
                        if root.shared_defaults_ready(session, cx) {
                            root.finish_batch_edit(true, window, cx);
                        }
                    })));
            }
        }
        (
            body,
            components::action_bar(
                palette,
                [
                    cancel.render(palette, window),
                    apply.render(palette, window),
                ],
            ),
        )
    }

    fn operation_form(
        &mut self,
        operation: Operation,
        palette: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (gpui::Div, gpui::Div) {
        use super::{
            audio_mix::audio_mix_ready_feedback,
            output,
            remux::{RemuxPresentation, remux_ready_feedback},
            text_input::{Changed, TextInput},
        };
        use crate::app::dialogs::OutputDraft;
        let batch_editing = self.core.navigation() == NavigationState::BatchEdit;
        let editing =
            batch_editing || matches!(self.core.navigation(), NavigationState::QueueEdit { .. });
        let mixer_sections = if operation == Operation::AudioMix {
            Some([
                self.mixer_tracks(palette, window, cx),
                components::separator(palette),
                self.mixer_normalization(palette, window, cx),
                components::separator(palette),
            ])
        } else {
            None
        };
        let extract_sections = (operation == Operation::AudioExtract).then(|| {
            [
                self.extract_tracks(palette, cx),
                components::separator(palette),
            ]
        });
        let (upscale_sections, upscale_ready) = if operation == Operation::VideoUpscale {
            let (body, ready) = self.upscale_form(palette, window, cx);
            (Some(body), ready)
        } else {
            (None, true)
        };
        let frame_sections = if operation == Operation::FrameCapture {
            let has_video = self
                .core
                .frame_context()
                .is_some_and(|(media, _)| !media.video_streams.is_empty());
            let form = self.frame_form(palette, window, cx);
            if !has_video && !editing {
                return (form, div());
            }
            Some(form)
        } else {
            None
        };
        let mixer_validation = if operation == Operation::AudioMix {
            self.core.audio_mix_validation()
        } else {
            None
        };
        let snapshot = match operation {
            Operation::Remux => self.core.remux_context().map(|(session, media, draft)| {
                let feedback = draft.validation(media).err().map(|error| {
                    remux_ready_feedback(&error, &RemuxPresentation::new(media))
                        .unwrap_or_else(|| error.to_string())
                });
                (
                    session,
                    usize::from(draft.container() == MediaContainer::Matroska),
                    draft.output_directory().to_path_buf(),
                    draft.output_filename_stem().to_string_lossy().into_owned(),
                    draft.output_filename_stem().to_str().is_some(),
                    feedback,
                )
            }),
            Operation::AudioMix => self.core.audio_mix_context().map(|(session, _, draft)| {
                let feedback = mixer_validation.and_then(Result::err).map(|error| {
                    audio_mix_ready_feedback(&error)
                        .map(str::to_owned)
                        .unwrap_or_else(|| error.to_string())
                });
                (
                    session,
                    usize::from(draft.container() == crate::audio_mix::model::OutputContainer::Mkv),
                    draft.output_directory().to_path_buf(),
                    draft.output_filename_stem().to_string_lossy().into_owned(),
                    draft.output_filename_stem().to_str().is_some(),
                    feedback,
                )
            }),
            Operation::AudioExtract => self.core.audio_extract_context().map(|(session, media, draft)| {
                let feedback = draft.validation(media).err().map(|error| {
                    super::audio_extract::ready_feedback(&error)
                        .map(str::to_owned)
                        .unwrap_or_else(|| match error {
                            crate::audio_extract::draft::AudioExtractReadyError::Request(error) => error.to_string(),
                            crate::audio_extract::draft::AudioExtractReadyError::NoAudioStreams => super::audio_extract::NO_AUDIO_FEEDBACK.to_owned(),
                            crate::audio_extract::draft::AudioExtractReadyError::TrackRequired => "Select one audio track.".to_owned(),
                        })
                });
                let format = super::audio_extract::FORMATS.iter().position(|format| *format == draft.format()).expect("supported format");
                (
                    session,
                    format,
                    draft.output_directory().to_path_buf(),
                    draft.output_filename_stem().to_string_lossy().into_owned(),
                    draft.output_filename_stem().to_str().is_some(),
                    feedback,
                )
            }),
            Operation::VideoUpscale => self.core.upscale_context().map(|(session, media, draft)| {
                let feedback = self.core.discovery.upscale_capabilities()
                    .and_then(|capabilities| draft.ready_validation(media, capabilities))
                    .and_then(Result::err)
                    .filter(|error| matches!(error, crate::upscale::validation::UpscaleValidationError::Output(_)))
                    .map(|error| error.to_string());
                (
                    session,
                    0,
                    draft.output_directory().to_path_buf(),
                    draft.output_filename_stem().to_string_lossy().into_owned(),
                    draft.output_filename_stem().to_str().is_some(),
                    feedback,
                )
            }),
            Operation::FrameCapture => self.core.frame_context().map(|(media, editor)| {
                use crate::frame_capture::draft::FrameCaptureReadyError;
                let feedback = editor.validation(media).err().map(|error| match error {
                    FrameCaptureReadyError::Timestamp(error) => error.to_string(),
                    FrameCaptureReadyError::Request(error) => error.to_string(),
                });
                (
                    editor.session_id,
                    usize::from(editor.format() == FRAME_FORMATS[1]),
                    editor.output_directory().to_path_buf(),
                    editor.output_filename_stem().to_string_lossy().into_owned(),
                    editor.output_filename_stem().to_str().is_some(),
                    feedback,
                )
            }),
        };
        let Some((session, format_index, directory, stem, editable_name, feedback)) = snapshot
        else {
            return (
                components::centered_state(
                    components::StateIcon::Error,
                    "Source unavailable",
                    "Return to file selection or the queue and choose a source.",
                    None,
                    palette,
                ),
                div(),
            );
        };
        let valid = feedback.is_none() && upscale_ready;
        let extract = operation == Operation::AudioExtract;
        let extract_extensions = super::audio_extract::FORMATS
            .map(crate::audio_extract::model::AudioExtractFormat::extension);
        let video_extensions = REMUX_FORMATS.map(MediaContainer::extension);
        let extensions: &[&str] = if extract {
            &extract_extensions
        } else if operation == Operation::FrameCapture {
            &["png", "jpg"]
        } else if operation == Operation::VideoUpscale {
            &["mp4"]
        } else {
            &video_extensions
        };
        let extension = extensions[format_index];
        let enabled = self.operation_editing_enabled() && self.core.discovery.ready().is_some();
        if self
            .output_controls
            .as_ref()
            .is_none_or(|field| field.session != session || field.operation != operation)
        {
            let input = cx.new(|cx| TextInput::new(stem.clone(), cx));
            let subscription = cx.subscribe(&input, move |root, _, change: &Changed, cx| {
                if !root.operation_editing_enabled() {
                    return;
                }
                match operation {
                    Operation::Remux => {
                        if let Some(draft) = root.core.remux_draft_mut(session) {
                            draft.set_output_filename_stem(change.0.clone().into());
                        }
                    }
                    Operation::AudioMix => {
                        if let Some((_, draft)) = root.core.audio_mix_draft_mut(session) {
                            draft.set_output_filename_stem(change.0.clone().into());
                        }
                    }
                    Operation::AudioExtract => {
                        if let Some((_, draft)) = root.core.audio_extract_draft_mut(session) {
                            draft.set_output_filename_stem(change.0.clone().into());
                        }
                    }
                    Operation::VideoUpscale => {
                        if let Some((_, draft)) = root.core.upscale_draft_mut(session) {
                            draft.set_output_filename_stem(change.0.clone().into());
                        }
                    }
                    Operation::FrameCapture => {
                        if let Some(draft) = root.core.frame_draft_mut(session) {
                            draft.set_output_filename_stem(change.0.clone().into());
                        }
                    }
                }
                cx.notify();
            });
            // Composition can change action readiness even before the typed value changes.
            let observation = cx.observe(&input, |_, _, cx| cx.notify());
            self.output_controls = Some(OutputControls {
                operation,
                session,
                input,
                _subscription: subscription,
                _observation: observation,
            });
        }
        let input = self
            .output_controls
            .as_ref()
            .expect("filename for current session")
            .input
            .clone();
        input.update(cx, |input, _| {
            input.sync(&stem, enabled && editable_name, palette)
        });
        let composing = input.read(cx).composing();
        let actions_enabled = enabled && !composing;
        let format = self.operation_format_control(
            operation,
            session,
            format_index,
            actions_enabled,
            palette,
            cx,
        );
        let mut browse = Button::new("browse-output", "Browse", Tone::Standard);
        browse.alternate_labels = &["Browse"];
        if self.file_dialog.is_pending() && self.browse_pending {
            browse.state = ActionState::Busy;
        } else if actions_enabled {
            browse.state =
                ActionState::Enabled(Box::new(cx.listener(move |root, event, window, cx| {
                    if !root.operation_editing_enabled() {
                        return;
                    }
                    if root.output_composing(session, cx) {
                        return;
                    }
                    let request = match operation {
                        Operation::Remux => root
                            .core
                            .remux_context()
                            .filter(|context| context.0 == session)
                            .map(|(id, _, draft)| OutputDraft::Remux(draft).request(id)),
                        Operation::AudioMix => root
                            .core
                            .audio_mix_context()
                            .filter(|context| context.0 == session)
                            .map(|(id, _, draft)| OutputDraft::AudioMix(draft).request(id)),
                        Operation::AudioExtract => root
                            .core
                            .audio_extract_context()
                            .filter(|context| context.0 == session)
                            .map(|(id, _, draft)| OutputDraft::AudioExtract(draft).request(id)),
                        Operation::VideoUpscale => root
                            .core
                            .upscale_context()
                            .filter(|context| context.0 == session)
                            .map(|(id, _, draft)| OutputDraft::Upscale(draft).request(id)),
                        Operation::FrameCapture => root
                            .core
                            .frame_context()
                            .filter(|(_, editor)| editor.session_id == session)
                            .map(|(_, editor)| {
                                OutputDraft::FrameCapture(&editor.selection).request(session)
                            }),
                    };
                    let Some(request) = request else {
                        return;
                    };
                    // Keep keyboard traversal intact, but do not restore a mouse
                    // activation to a focused Browse button after the native dialog.
                    let focus = if matches!(event, gpui::ClickEvent::Keyboard(_)) {
                        &root.browse_focus
                    } else {
                        &root.focus
                    };
                    window.focus(focus, cx);
                    root.start_file_dialog(request, window, cx);
                })));
        }
        let browse_enabled = matches!(&browse.state, ActionState::Enabled(_));
        let browse = browse
            .render(palette, window)
            .when(browse_enabled, |button| {
                button.track_focus(&self.browse_focus)
            });
        let error = if batch_editing {
            self.core
                .active_batch_editor()
                .and_then(|edit| edit.error.as_ref())
        } else if editing {
            self.core.queue_edit().and_then(|edit| edit.error.as_ref())
        } else {
            self.core
                .operation_action_error
                .as_ref()
                .filter(|(owner, _)| *owner == operation)
                .map(|(_, error)| error)
        };
        let body = div()
            .flex()
            .flex_col()
            .gap(ui_px(M.related))
            .w_full()
            .min_w_0()
            .children(mixer_sections.into_iter().flatten())
            .children(extract_sections.into_iter().flatten())
            .children(upscale_sections)
            .children(frame_sections)
            .child(
                output::OutputRow {
                    format,
                    filename: input,
                    extension,
                    extensions,
                    directory: &directory,
                    browse,
                }
                .render(palette, window),
            )
            .children((!editable_name).then(|| {
                components::inline_message(
                    "This filename cannot be represented as text. Use Browse to choose a new name.",
                    palette,
                )
            }))
            .children(
                feedback
                    .filter(|_| {
                        operation != Operation::FrameCapture
                            || self.core.frame_context().is_some_and(|(media, editor)| {
                                editor.valid_position(media).is_some()
                            })
                    })
                    .map(|text| components::inline_message(text, palette)),
            )
            .children(error.map(|error| {
                components::inline_message(
                    format!(
                        "{} {} {}",
                        error.message(),
                        error.guidance().unwrap_or_default(),
                        error.diagnostic().unwrap_or_default()
                    ),
                    palette,
                )
            }))
            .children(
                self.core
                    .queue_action_error
                    .as_ref()
                    .map(|error| components::inline_message(error.clone(), palette)),
            );
        let ready = actions_enabled
            && valid
            && (operation != Operation::VideoUpscale || self.upscale_fields_valid(session, cx))
            && (operation != Operation::FrameCapture || self.frame_fields_ready(session, cx));
        let mut actions = Vec::new();
        if editing {
            let mut cancel = Button::new(
                "cancel-queue-edit",
                if batch_editing {
                    super::CANCEL_BATCH_EDIT_LABEL
                } else {
                    super::CANCEL_QUEUE_EDIT_LABEL
                },
                Tone::Standard,
            );
            if self.can_navigate() {
                cancel.state =
                    ActionState::Enabled(Box::new(cx.listener(move |root, _, window, cx| {
                        if batch_editing {
                            root.finish_batch_edit(false, window, cx);
                        } else {
                            root.finish_queue_edit(false, window, cx);
                        }
                    })));
            }
            let mut save = Button::new(
                "save-queue-edit",
                if batch_editing {
                    super::SAVE_BATCH_OVERRIDE_LABEL
                } else {
                    super::SAVE_QUEUE_CHANGES_LABEL
                },
                Tone::Primary,
            );
            if ready && (batch_editing || self.core.queue.scheduler().can_edit()) {
                save.state =
                    ActionState::Enabled(Box::new(cx.listener(move |root, _, window, cx| {
                        if root.operation_session(operation) == Some(session)
                            && !root.output_composing(session, cx)
                            && (operation != Operation::FrameCapture
                                || root.frame_fields_ready(session, cx))
                            && (operation != Operation::VideoUpscale
                                || root.upscale_fields_valid(session, cx))
                        {
                            if batch_editing {
                                root.finish_batch_edit(true, window, cx);
                            } else {
                                root.finish_queue_edit(true, window, cx);
                            }
                        }
                    })));
            }
            if batch_editing && self.core.can_reset_batch_override() {
                let mut reset = Button::new(
                    "reset-batch-override",
                    "Use shared settings",
                    Tone::Standard,
                );
                if self.can_navigate() {
                    reset.state =
                        ActionState::Enabled(Box::new(cx.listener(move |root, _, window, cx| {
                            if !root.can_navigate()
                                || root.operation_session(operation) != Some(session)
                            {
                                return;
                            }
                            if let Some(target) =
                                root.core.active_batch_editor().map(|edit| edit.target)
                                && root.core.reset_batch_override()
                            {
                                root.restore_batch_focus(target, window, cx);
                                cx.notify();
                            }
                        })));
                }
                actions.push(components::with_help_tooltip(reset.render(palette, window), "Discard individual settings and use the current shared settings for this file.", false, palette));
            }
            actions.extend([cancel.render(palette, window), save.render(palette, window)]);
        } else {
            if operation == Operation::FrameCapture {
                use crate::app::frame_capture::FrameCopyStatus;
                let status = self
                    .core
                    .frame_context()
                    .map(|(_, editor)| editor.copy_status)
                    .unwrap_or_default();
                let mut copy = Button::new(
                    "copy-frame",
                    if status == FrameCopyStatus::Copied {
                        "Copied"
                    } else {
                        "Copy frame"
                    },
                    Tone::Standard,
                );
                copy.alternate_labels = &["Copy frame", "Copied"];
                if !self.core.frame_work.copy_active()
                    && self.can_navigate()
                    && !self.core.source_workspace_is_inspecting()
                    && self.frame_position_committed(session, cx)
                    && self.core.frame_copy_allowed(session)
                {
                    copy.state = ActionState::Enabled(self.shortcut_click(
                        Command::CopyFrame,
                        cx,
                        move |root, _, cx| {
                            if root.can_navigate() && root.frame_position_committed(session, cx) {
                                let wake = root.wake.clone();
                                root.core.start_frame_copy(
                                    session,
                                    crate::media::process::MediaProcessWake::new(move |_| {
                                        background::notify(&wake)
                                    }),
                                );
                                cx.notify();
                            }
                        },
                    ));
                }
                actions.push(
                    copy.render_leading_icon(components::IconRole::Copy, palette, window)
                        .aria_label("Copy frame")
                        .when(status == FrameCopyStatus::Copied, |button| {
                            button.aria_description("Copied")
                        }),
                );
            }
            if self.core.source_workspace_entry_id().is_some()
                && self.core.source_workspace_is_editable()
                && self.core.queue.scheduler().can_edit()
            {
                let blocker = self.core.start_blocker();
                let mut start = Button::new("process-now", self.core.start_label(), Tone::Primary);
                start.alternate_labels = &["Start processing", "Start queue"];
                if ready && blocker.is_none() {
                    start.state = ActionState::Enabled(self.shortcut_click(
                        Command::Start,
                        cx,
                        move |root, window, cx| {
                            root.start_source_workspace(operation, session, window, cx)
                        },
                    ));
                }
                let start = start.render(palette, window);
                let tooltip = if !ready {
                    Some("Complete the operation settings before processing.".to_owned())
                } else {
                    blocker
                };
                actions.push(if let Some(tooltip) = tooltip {
                    components::with_tooltip(start, tooltip, palette)
                } else {
                    start
                });
            }
        }
        (body, components::action_bar(palette, actions))
    }

    fn upscale_fields_valid(&self, session: u64, cx: &App) -> bool {
        use super::upscale::{parse_custom_dimensions, parse_quality};
        let Some((id, media, draft)) = self.core.upscale_context() else {
            return false;
        };
        if id != session {
            return false;
        }
        if draft.target().is_custom()
            && !self.upscale_controls.as_ref().is_some_and(|controls| {
                controls.session == session
                    && parse_custom_dimensions(&controls.values).ok()
                        == Some(draft.target().boundary())
                    && controls
                        .inputs
                        .iter()
                        .all(|input| !input.read(cx).composing())
            })
        {
            return false;
        }
        let Some(capabilities) = self.core.discovery.upscale_capabilities() else {
            return false;
        };
        let shared = self.core.shared_defaults_editor().is_some();
        let encoder = if shared {
            crate::app::upscale::shared_quality(draft, capabilities)
        } else {
            draft
                .request_for_capabilities(media, capabilities)
                .and_then(|request| request.resolve_video_encoder().ok())
        };
        let Some(encoder) = encoder else {
            return shared;
        };
        self.upscale_quality.as_ref().is_some_and(|field| {
            field.session == session
                && field.codec == draft.codec()
                && field.backend == encoder.backend
                && parse_quality(field.backend, &field.value) == Some(encoder.quality)
                && !field.input.read(cx).composing()
        })
    }

    fn frame_position_committed(&self, session: u64, cx: &App) -> bool {
        self.frame_controls.as_ref().is_some_and(|controls| {
            controls.session == session && !controls.input.read(cx).composing()
        })
    }

    fn frame_fields_ready(&self, session: u64, cx: &App) -> bool {
        self.frame_position_committed(session, cx)
            && self.core.frame_context().is_some_and(|(media, editor)| {
                editor.session_id == session
                    && !self.core.frame_work.playback_active()
                    && editor.pending_step.is_none()
                    && editor.can_capture(media)
            })
    }

    fn output_composing(&self, session: u64, cx: &App) -> bool {
        self.output_controls
            .as_ref()
            .is_some_and(|field| field.session == session && field.input.read(cx).composing())
    }

    fn start_source_workspace(
        &mut self,
        operation: Operation,
        session: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_navigate()
            || self.core.source_entry.is_none()
            || !self.core.source_workspace_is_editable()
            || self.operation_session(operation) != Some(session)
            || self.output_composing(session, cx)
            || (operation == Operation::VideoUpscale && !self.upscale_fields_valid(session, cx))
            || (operation == Operation::FrameCapture && !self.frame_fields_ready(session, cx))
        {
            return;
        }
        let progress = &mut self.progress_wake;
        if matches!(
            self.core
                .queue_action(QueueAction::Start, || progress.begin()),
            QueueEffect::Handled(true)
        ) {
            let queue_action_error = self.core.queue_action_error.take();
            if self.core.enter_queue() {
                self.core.queue_action_error = queue_action_error;
                self.invalidate_drag();
                self.resume_frame_position(cx);
                window.focus(&self.queue_back_focus, cx);
            } else {
                self.core.queue_action_error = queue_action_error;
            }
        }
        cx.notify();
    }

    fn start_file_dialog(
        &mut self,
        request: FileDialogRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.exit != ExitState::Open || self.file_dialog.is_pending() {
            return;
        }
        self.invalidate_drag();
        let request = self.core.prepare_file_dialog_request(request);
        let target = request.target();
        let origin = InputDialogOrigin::capture(&self.core);
        match self.file_dialog.request(request) {
            Ok(()) => {
                self.dialog_origin = Some(origin);
                self.browse_pending = target.output().is_some();
                self.picker_focus = window.focused(cx).or_else(|| Some(self.open_focus.clone()));
            }
            Err(FileDialogStartError::AlreadyPending) => return,
            Err(error) => self.apply_dialog(
                origin,
                FileDialogCompletion {
                    target,
                    outcome: DialogOutcome::Failed(error.to_string()),
                },
            ),
        }
        cx.notify();
    }

    fn apply_dialog(&mut self, origin: InputDialogOrigin, completion: FileDialogCompletion) {
        if completion.target == DialogTarget::OutputFolder {
            self.settle_output_folder(completion.outcome);
            return;
        }
        if matches!(
            completion.target,
            DialogTarget::ThemeImport | DialogTarget::ThemeExport
        ) {
            self.settle_theme_dialog(completion);
            return;
        }
        let before = self.core.settings.clone();
        let wake = self.wake.clone();
        self.core
            .settle_native_dialog(origin, completion, move || background::notify(&wake));
        self.persist_changed_settings(&before);
    }

    fn set_theme_preference(&mut self, theme: ThemePreference, cx: &mut Context<Self>) {
        if self.core.settings.theme() == theme {
            return;
        }
        let before = self.core.settings.clone();
        self.core.settings.set_theme(theme);
        cx.set_window_appearance(native_window_appearance(theme));
        self.persist_changed_settings(&before);
        cx.notify();
    }

    fn set_typeface_preference(
        &mut self,
        family: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let before = self.core.settings.clone();
        self.core.settings.set_typeface(family);
        super::design::apply_typeface(self.core.settings.typeface(), cx.text_system());
        self.persist_changed_settings(&before);
        window.refresh();
        cx.notify();
    }

    fn set_font_size_preference(&mut self, size: u8, window: &mut Window, cx: &mut Context<Self>) {
        let before = self.core.settings.clone();
        self.core.settings.set_font_size(size);
        if self.core.settings == before {
            return;
        }
        super::design::apply_font_size(self.core.settings.font_size());
        self.persist_changed_settings(&before);
        window.refresh();
        cx.notify();
    }

    fn set_ui_zoom_preference(&mut self, zoom: u8, window: &mut Window, cx: &mut Context<Self>) {
        let before = self.core.settings.clone();
        self.core.settings.set_ui_zoom(zoom);
        if self.core.settings == before {
            return;
        }
        super::design::apply_ui_zoom(self.core.settings.ui_zoom());
        self.persist_changed_settings(&before);
        window.refresh();
        cx.notify();
    }

    fn set_content_width_preference(
        &mut self,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_navigate() || self.core.settings.constrain_content_width() == enabled {
            return;
        }
        let before = self.core.settings.clone();
        self.core.settings.set_constrain_content_width(enabled);
        super::design::apply_content_width_constraint(enabled);
        self.persist_changed_settings(&before);
        window.refresh();
        cx.notify();
    }

    fn change_corner_radius(
        &mut self,
        change: impl FnOnce(&mut AppSettings),
        settled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_navigate() {
            return;
        }
        let before = (
            self.core.settings.corner_radius(),
            self.core.settings.corner_radius_choice(),
        );
        change(&mut self.core.settings);
        let radius = self.core.settings.corner_radius();
        let changed = before != (radius, self.core.settings.corner_radius_choice());
        self.settings_dirty |= changed;
        if settled {
            self.persist_settings();
        }
        if changed {
            super::design::apply_corner_radius(radius);
            window.refresh();
            cx.notify();
        }
    }

    fn set_density_preference(
        &mut self,
        density: settings::InterfaceDensity,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let before = self.core.settings.clone();
        self.core.settings.set_interface_density(density);
        if self.core.settings == before {
            return;
        }
        super::design::apply_density(self.core.settings.interface_density());
        self.persist_changed_settings(&before);
        window.refresh();
        cx.notify();
    }

    fn set_icon_pack_preference(
        &mut self,
        preference: settings::IconPackPreference,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let before = self.core.settings.clone();
        self.core.settings.set_icon_pack(preference);
        if self.core.settings == before {
            return;
        }
        super::icons::apply_pack(preference);
        self.persist_changed_settings(&before);
        window.refresh();
        cx.notify();
    }

    fn cancel_appearance_drags(&self, cx: &mut Context<Self>) {
        for slider in [
            &self.corner_radius_slider,
            &self.window_opacity_slider,
            &self.contrast_slider,
        ] {
            slider.update(cx, |slider, _| slider.cancel_drag());
        }
    }

    fn window_background(&self) -> settings::WindowBackground {
        self.core
            .settings
            .window_background(self.window_capabilities)
    }

    fn effective_contrast(&self) -> settings::ContrastLevel {
        self.core
            .settings
            .effective_contrast(self.window_capabilities)
    }

    fn apply_window_background(&mut self, window: &Window) -> bool {
        let mode = self.window_background().mode;
        let system_backdrops = self.window_capabilities.mica;
        if let Err(error) = self.backdrop_lifecycle.reconcile(mode, |previous, next| {
            native::apply_window_background(window, previous, next, system_backdrops)
        }) {
            eprintln!("Could not change window backdrop: {error}");
            return false;
        }
        true
    }

    fn release_window_backdrop_after_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.window_background().mode != settings::BackgroundMode::Opaque
            || !self
                .backdrop_lifecycle
                .schedule_release_after_opaque_frame()
        {
            return;
        }
        // Schedule from render, after selecting an opaque workspace backing,
        // not from the switch event. Pinned GPUI presents that frame before
        // invoking the next-frame callback. The native adapter synchronizes
        // its submission before retiring the old material.
        cx.on_next_frame(window, |root, window, _| {
            let desired = root.window_background().mode;
            let system_backdrops = root.window_capabilities.mica;
            if let Err(error) =
                root.backdrop_lifecycle
                    .release_after_frame(desired, |previous, next| {
                        native::apply_window_background(window, previous, next, system_backdrops)
                    })
            {
                eprintln!("Could not release window backdrop: {error}");
            }
        });
    }

    fn restore_translucency_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .translucency_dependents_focus
            .contains_focused(window, cx)
        {
            self.translucency_focus.focus(window, cx);
        }
    }

    fn set_window_translucent_preference(
        &mut self,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_navigate()
            || !self.window_capabilities.composition
            || self.window_capabilities.high_contrast
        {
            return;
        }
        let before = self.core.settings.clone();
        if !enabled {
            self.window_opacity_slider
                .update(cx, |slider, _| slider.cancel_drag());
            self.restore_translucency_focus(window, cx);
        }
        self.core.settings.set_window_translucent(enabled);
        if !self.apply_window_background(window) {
            self.core.settings = before;
            cx.notify();
            return;
        }
        self.persist_changed_settings(&before);
        window.refresh();
        cx.notify();
    }

    fn set_window_backdrop_preference(
        &mut self,
        backdrop: settings::WindowBackdrop,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_navigate()
            || self.window_background().mode == settings::BackgroundMode::Opaque
            || (backdrop == settings::WindowBackdrop::Mica && !self.window_capabilities.mica)
        {
            return;
        }
        let before = self.core.settings.clone();
        self.core.settings.set_window_backdrop(backdrop);
        if !self.apply_window_background(window) {
            self.core.settings = before;
            cx.notify();
            return;
        }
        self.persist_changed_settings(&before);
        window.refresh();
        cx.notify();
    }

    fn set_window_opacity_preference(
        &mut self,
        opacity: u8,
        settled: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.window_background().mode == settings::BackgroundMode::Opaque
            || self.exit != ExitState::Open
        {
            return;
        }
        let before = self.core.settings.window_opacity();
        self.core.settings.set_window_opacity(opacity);
        let changed = before != self.core.settings.window_opacity();
        self.settings_dirty |= changed;
        if settled {
            self.persist_settings();
        }
        if changed || settled {
            cx.notify();
        }
    }

    fn set_contrast_preference(
        &mut self,
        value: u8,
        settled: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.window_capabilities.high_contrast || self.exit != ExitState::Open {
            return;
        }
        let before = self.effective_contrast();
        self.core.settings.set_contrast(value);
        let changed = before != self.effective_contrast();
        self.settings_dirty |= changed;
        if settled {
            self.persist_settings();
        }
        if changed || settled {
            cx.notify();
        }
    }

    fn refresh_high_contrast(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let high_contrast = native::high_contrast_enabled();
        if self.window_capabilities.high_contrast == high_contrast {
            return;
        }
        self.window_capabilities.high_contrast = high_contrast;
        if high_contrast {
            self.cancel_appearance_drags(cx);
            self.restore_translucency_focus(window, cx);
            self.persist_settings();
        }
        if !self.apply_window_background(window) {
            // A failed native activation must not expose an unfiltered desktop.
            self.window_capabilities.composition = false;
            self.apply_window_background(window);
        }
        window.refresh();
        cx.notify();
    }

    fn set_animation_speed_preference(
        &mut self,
        speed: u8,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let before = self.core.settings.clone();
        self.core.settings.set_animation_speed(speed);
        if self.core.settings == before {
            return;
        }
        self.refresh_os_motion(window, cx);
        self.persist_changed_settings(&before);
        window.refresh();
        cx.notify();
    }

    fn set_reduce_motion_preference(
        &mut self,
        preference: ReduceMotion,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let before = self.core.settings.clone();
        self.core.settings.set_reduce_motion(preference);
        if self.core.settings == before {
            return;
        }
        self.refresh_os_motion(window, cx);
        self.persist_changed_settings(&before);
        window.refresh();
        cx.notify();
    }

    fn refresh_os_motion(&self, window: &mut Window, cx: &mut Context<Self>) {
        let reduced = self
            .core
            .settings
            .reduce_motion()
            .resolve(native::reduce_motion());
        let old = super::design::effective_motion();
        cx.set_reduce_motion(reduced);
        super::design::apply_motion(self.core.settings.animation_speed(), reduced);
        if old != super::design::effective_motion() {
            window.refresh();
            cx.notify();
        }
    }

    fn change_interface(
        &mut self,
        change: impl FnOnce(&mut settings::InterfaceSettings),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_navigate()
            || !matches!(self.core.navigation(), NavigationState::Settings { .. })
            || self.settings_page != SettingsPage::Interface
        {
            return;
        }
        let before = self.core.settings.clone();
        self.core.settings.update_interface(change);
        let old = before.interface.window;
        let new = self.core.settings.interface.window;
        if old.always_on_top != new.always_on_top {
            match WindowOwner::from_window(window)
                .and_then(|owner| native::set_always_on_top(owner, new.always_on_top))
            {
                Ok(()) => self.window_preference_error = None,
                Err(error) => {
                    self.core.settings.interface.window.always_on_top = old.always_on_top;
                    self.window_preference_error = Some(error);
                }
            }
        }
        if old.remember_geometry != new.remember_geometry {
            self.window_geometry_save = None;
            if new.remember_geometry {
                self.capture_window_geometry(window, cx);
            }
        }
        if self.core.settings != before {
            components::apply_help_tooltips(self.core.settings.interface.help_tooltips);
            self.persist_changed_settings(&before);
        }
        cx.notify();
    }

    fn capture_window_geometry(&mut self, window: &Window, cx: &App) {
        if !self.core.settings.interface.window.remember_geometry || window.is_fullscreen() {
            return;
        }
        let Some((monitor, x, y, width, height)) = native::normal_window_bounds(window) else {
            return;
        };
        let Some(display) = cx.find_display(gpui::DisplayId::new(monitor)) else {
            return;
        };
        let Ok(id) = display.uuid() else {
            return;
        };
        let scale = window.scale_factor();
        let work = display.visible_bounds();
        self.core.settings.remember_window(RememberedWindow {
            display: id.to_string(),
            x: (x as f32 / scale - work.origin.x.as_f32()).round() as i32,
            y: (y as f32 / scale - work.origin.y.as_f32()).round() as i32,
            width: (width as f32 / scale).round() as u16,
            height: (height as f32 / scale - title_bar::HEIGHT).round() as u16,
        });
    }

    fn schedule_window_geometry_save(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !self.core.settings.interface.window.remember_geometry || self.exit != ExitState::Open {
            return;
        }
        // Replace the pending task on each bounds event; no polling or writes during a drag.
        let timer = cx.background_executor().timer(Duration::from_millis(350));
        self.window_geometry_save = Some(cx.spawn_in(window, async move |root, cx| {
            timer.await;
            let _ = root.update_in(cx, |root, window, cx| {
                let before = root.core.settings.clone();
                root.capture_window_geometry(window, cx);
                let had_error = root.settings_error.is_some();
                root.persist_changed_settings(&before);
                if had_error || root.settings_error.is_some() {
                    cx.notify();
                }
            });
        }));
    }

    fn render_operation_button(
        &self,
        button: Button<'_>,
        operation: Operation,
        palette: Palette,
        window: &Window,
    ) -> gpui::Stateful<gpui::Div> {
        if self.core.settings.interface.show_operation_icons {
            button.render_leading_icon(super::icons::operation_icon(operation), palette, window)
        } else {
            button.render(palette, window)
        }
    }

    fn persist_changed_settings(&mut self, before: &AppSettings) {
        if &self.core.settings != before {
            self.settings_dirty = true;
            self.persist_settings();
        }
    }

    fn persist_settings(&mut self) {
        if !self.settings_dirty {
            return;
        }
        if self.settings_path.is_none() {
            match settings::settings_path() {
                Ok(path) => self.settings_path = Some(path),
                Err(error) => {
                    self.settings_error = Some(error);
                    return;
                }
            }
        }
        match self.core.settings.save(
            self.settings_path
                .as_deref()
                .expect("settings path resolved"),
        ) {
            Ok(()) => {
                self.settings_dirty = false;
                self.settings_error = None;
            }
            Err(error) => self.settings_error = Some(error),
        }
    }

    fn poll_file_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(completion) = self.file_dialog.poll() else {
            return;
        };
        self.browse_pending = false;
        let origin = self.dialog_origin.take();
        if let Some(origin) = origin.filter(|_| !self.core.is_closing()) {
            self.apply_dialog(origin, completion);
        }
        if let Some(focus) = self.picker_focus.take() {
            if self.exit == ExitState::Open {
                // Restore the initiating control when still actionable; otherwise use the root.
                if self.core.navigation() == NavigationState::BatchSetup {
                    if self.can_append_batch_files() {
                        window.focus(&self.batch_add_focus, cx);
                    } else {
                        window.focus(&self.focus, cx);
                    }
                } else if self.can_open_files()
                    || self.can_add_queue_files()
                    || focus != self.open_focus
                {
                    window.focus(&focus, cx);
                } else {
                    window.focus(&self.focus, cx);
                }
            } else if self.exit == ExitState::Confirming {
                self.previous_focus = Some(focus);
                self.confirmation_modal.focus_cancel(window, cx);
            }
        }
        cx.notify();
    }

    fn settle_background(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.exit == ExitState::Failed {
            return;
        }
        self.poll_file_dialog(window, cx);
        let progress = &mut self.progress_wake;
        if self.core.is_closing() {
            if self.core.poll_shutdown(|| progress.begin()) && !self.file_dialog.is_pending() {
                if self.core.shutdown_failure().is_some() {
                    self.exit = ExitState::Failed;
                    window.focus(&self.dialog_focus, cx);
                    cx.notify();
                } else {
                    window.remove_window();
                }
            }
        } else {
            let last_operation = self.core.settings.last_operation();
            let changed = self.core.poll_background(|| progress.begin());
            if self.core.settings.last_operation() != last_operation {
                self.settings_dirty = true;
                self.persist_settings();
            }
            self.resume_frame_position(cx);
            let wake = self.wake.clone();
            let frame_changed = self
                .core
                .poll_frame_position(Instant::now(), move || background::notify(&wake));
            let wake = self.wake.clone();
            let copy_changed = self.core.poll_frame_copy(
                WindowOwner::from_window(window)
                    .ok()
                    .map(WindowOwner::native_handle),
                move || background::notify(&wake),
            );
            if !changed && !frame_changed && !copy_changed {
                return;
            }
            if self.can_navigate()
                && self.core.queue_origin().is_some()
                && let Some(focused) = window.focused(cx)
                && let Some((&(id, action), _)) = self
                    .waiting_focus
                    .iter()
                    .find(|(_, handle)| **handle == focused)
            {
                match WaitingControls::for_job(self.core.queue.scheduler(), id) {
                    Some(controls) if !controls.allows(action) => {
                        self.focus_waiting_after(id, controls.index, action, window, cx)
                    }
                    None => window.focus(&self.queue_back_focus, cx),
                    _ => {}
                }
            }
            cx.notify();
        }
    }

    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.exit != ExitState::Open {
            return;
        }
        if self.shortcut_edit.is_some() {
            self.dismiss_shortcut_edit(window, cx);
        }
        if self.theme_remove_id.is_some() {
            self.resolve_theme_removal(false, window, cx);
        }
        if self.queue_confirmation.is_some() {
            self.resolve_queue_confirmation(false, window, cx);
        }
        if self.queue_removal.is_some() {
            self.resolve_queue_removal(false, window, cx);
        }
        if self.bulk_edit_confirmation.is_some() {
            self.resolve_bulk_edit_confirmation(false, window, cx);
        }
        if self.pending_batch_operation.is_some() {
            self.resolve_batch_operation(false, window, cx);
        }
        self.invalidate_drag();
        if self.core.queue.scheduler().pending_count() == 0 && !self.core.queue_bulk_edit_dirty() {
            self.begin_close(window, cx);
        } else {
            self.previous_focus = window.focused(cx);
            self.exit = ExitState::Confirming;
            self.confirmation_modal.focus_cancel(window, cx);
            cx.notify();
        }
    }

    fn dismiss_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.exit != ExitState::Confirming {
            return;
        }
        self.exit = ExitState::Open;
        let focus = self
            .previous_focus
            .take()
            .unwrap_or_else(|| self.focus.clone());
        // The retry action may have disappeared while background discovery settled.
        if (focus == self.retry_focus
            && !matches!(self.core.discovery.state(), MediaToolsState::Unavailable(_)))
            || (focus == self.open_focus && !self.can_open_files() && !self.can_add_queue_files())
        {
            window.focus(&self.focus, cx);
        } else {
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    fn begin_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.core.begin_shutdown() {
            self.window_geometry_save = None;
            let before = self.core.settings.clone();
            self.capture_window_geometry(window, cx);
            self.persist_changed_settings(&before);
            self.persist_settings();
            self.frame_preview.clear(window);
            self.exit = ExitState::Settling;
            self.previous_focus = None;
            window.focus(&self.focus, cx);
            cx.notify();
            self.settle_background(window, cx);
        }
    }

    fn discovery_view(&self, palette: Palette, window: &Window, cx: &Context<Self>) -> gpui::Div {
        match self.core.discovery.state() {
            MediaToolsState::Ready(_) => div(),
            MediaToolsState::Unavailable(error) => {
                let mut retry = Button::new("retry-tools", "Retry", Tone::Standard);
                if self.exit == ExitState::Open && !self.core.discovery.is_pending() {
                    retry.state =
                        ActionState::Enabled(Box::new(cx.listener(|root, _, window, cx| {
                            if root.retry_discovery() {
                                if root.core.discovery.ready().is_some() {
                                    window.focus(&root.focus, cx);
                                }
                                cx.notify();
                            }
                        })));
                }
                let error = crate::media::error::MediaError::from_tools_error(error);
                components::centered_state(
                    components::StateIcon::Error,
                    "Media tools unavailable",
                    format!(
                        "{} {}",
                        error.message(),
                        error.guidance().unwrap_or_default()
                    ),
                    Some(retry.render(palette, window).track_focus(&self.retry_focus)),
                    palette,
                )
            }
        }
    }

    fn exit_confirmation_view(
        &self,
        palette: Palette,
        window: &Window,
        cx: &Context<Self>,
    ) -> gpui::Deferred {
        let mut keep = Button::new("keep-working", "Keep working", Tone::Standard);
        keep.state = ActionState::Enabled(Box::new(
            cx.listener(|root, _, window, cx| root.dismiss_close(window, cx)),
        ));
        let mut exit = Button::new("confirm-exit", "Exit", Tone::Primary);
        exit.state = ActionState::Enabled(Box::new(cx.listener(|root, _, window, cx| {
            if root.exit == ExitState::Confirming {
                root.begin_close(window, cx);
            }
        })));
        let message = if self.core.queue_bulk_edit_dirty() {
            "Discard unapplied bulk settings, cancel unfinished jobs and exit? Completed files are kept."
        } else {
            "Cancel unfinished jobs and exit? Completed files are kept."
        };
        self.confirmation_modal
            .render("Exit Apollo?", message, keep, exit, palette, window)
    }

    fn exit_view(&self, palette: Palette, window: &Window, cx: &Context<Self>) -> gpui::Div {
        match self.exit {
            ExitState::Settling => {
                components::centered_spinner("shutdown", "Closing Apollo", palette)
            }
            ExitState::Failed => {
                let mut exit = Button::new("acknowledge-close", "Exit", Tone::Primary);
                exit.state = ActionState::Enabled(Box::new(cx.listener(|root, _, window, _| {
                    if root.exit == ExitState::Failed {
                        window.remove_window();
                    }
                })));
                let mut message =
                    "Existing output files are kept. Check the diagnostic before exiting."
                        .to_owned();
                if let Some(error) = self.core.shutdown_failure() {
                    message.push_str("\n\n");
                    message.push_str(&error.to_string());
                }
                components::centered_state(
                    components::StateIcon::Error,
                    "A job failed while closing",
                    message,
                    Some(exit.render(palette, window).track_focus(&self.dialog_focus)),
                    palette,
                )
            }
            ExitState::Open | ExitState::Confirming => div(),
        }
    }
}

impl Render for ApolloRoot {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.shortcut_actions.get_mut().clear();
        let scroll_surface = SurfaceKey::current(&self.core);
        if self.scroll_surface != Some(scroll_surface) || !self.can_navigate() {
            self.page_scroll.stop();
            self.batch_scroll.stop();
            self.settings_scroll.stop();
            for scroll in &self.theme_scroll {
                scroll.stop();
            }
            self.scroll_surface = Some(scroll_surface);
        }
        self.release_window_backdrop_after_frame(window, cx);
        let opacity = self.window_background().opacity;
        let palette = self
            .themes
            .effective(
                self.core.settings.theme(),
                window.appearance() == WindowAppearance::Light,
            )
            .palette
            .for_window(self.window_background(), self.effective_contrast());
        let accepted = if self.core.is_closing() || self.core.discovery.ready().is_none() {
            None
        } else {
            self.core.frame_context().and_then(|(_, editor)| {
                editor
                    .preview
                    .retained_image()
                    .map(|(_, image)| (editor.session_id, image))
            })
        };
        self.frame_preview.sync(accepted, window);
        if self
            .output_controls
            .as_ref()
            .is_some_and(|field| self.operation_session(field.operation) != Some(field.session))
        {
            self.output_controls = None;
        }
        if self
            .format_control
            .as_ref()
            .is_some_and(|field| self.operation_session(field.operation) != Some(field.session))
        {
            self.format_control = None;
        }
        if self.shared_timestamp.as_ref().is_some_and(|field| {
            self.core
                .shared_defaults_editor()
                .is_none_or(|edit| edit.session_id != field.session)
        }) {
            self.shared_timestamp = None;
        }
        if self.core.navigation() != NavigationState::BatchSetup {
            self.pending_batch_operation = None;
        }
        if self.core.batch_setup.is_none() {
            self.batch_item_focus.clear();
            self.batch_scroll.jump(0.);
            self.batch_whole_page_scroll.set(true);
        }
        if self.mixer_controls.as_ref().is_some_and(|controls| {
            self.core.audio_mix_context().map(|context| context.0) != Some(controls.session)
        }) {
            self.mixer_controls = None;
        }
        if self.upscale_controls.as_ref().is_some_and(|controls| {
            self.core.source_workspace_session_id() != Some(controls.session)
                && self.core.upscale_context().map(|context| context.0) != Some(controls.session)
        }) {
            self.upscale_controls = None;
        }
        if self
            .upscale_encoding_controls
            .as_ref()
            .is_some_and(|controls| {
                self.core.upscale_context().map(|context| context.0) != Some(controls.session)
            })
        {
            self.upscale_encoding_controls = None;
        }
        if self.upscale_quality.as_ref().is_some_and(|field| {
            self.core.source_workspace_session_id() != Some(field.session)
                && self.core.upscale_context().map(|context| context.0) != Some(field.session)
        }) {
            self.upscale_quality = None;
        }
        if !cx.has_active_drag() {
            self.external_drop.reset();
        }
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
        if !matches!(route, NavigationState::Settings { .. }) || self.exit != ExitState::Open {
            self.typeface_picker
                .update(cx, |picker, cx| picker.close(cx));
            self.default_operation_dropdown
                .update(cx, |dropdown, cx| dropdown.close(cx));
            self.window_size_dropdown
                .update(cx, |dropdown, cx| dropdown.close(cx));
        }
        let landing = route == NavigationState::NoSource;
        let landing_error = landing
            && landing_content(&self.core) == LandingContent::Ready
            && self.core.source.error().is_some();
        let (header, surface, footer) = match route {
            NavigationState::NoSource => (
                div().flex().justify_center().child(file_intake::wordmark()),
                match landing_content(&self.core) {
                    LandingContent::Inspecting => {
                        components::centered_spinner("source-inspection", "Checking file", palette)
                    }
                    LandingContent::ToolsUnavailable => self.discovery_view(palette, window, cx),
                    LandingContent::Ready => match self.core.source.error() {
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
                        ),
                    },
                },
                div()
                    .flex()
                    .justify_center()
                    .child(queue.render(palette, window)),
            ),
            NavigationState::SourceWorkspace { active_operation } => {
                let close_label = if self.core.source_workspace_return_to().is_some() {
                    "Back to queue"
                } else {
                    "Back to file selection"
                };
                let selector = components::selector(Operation::ALL.map(|operation| {
                    let mut button =
                        Button::new(operation.label(), operation.label(), Tone::Standard);
                    if self.core.source_workspace_is_editable() {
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
                        self.core.settings.interface.show_source_metadata,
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
                    let subtitle = self
                        .core
                        .source_workspace_is_inspecting()
                        .then(|| "Checking file".to_owned());
                    shell::header_row(
                        Some(self.render_close_source_button(close_label, palette, window, cx)),
                        title,
                        TextRole::SectionHeading,
                        subtitle,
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
                if self.core.source_workspace_is_inspecting() {
                    (
                        header,
                        components::centered_spinner("source-inspection", "Checking file", palette),
                        div(),
                    )
                } else if let Some(error) = self.core.source_workspace_error() {
                    (
                        header,
                        components::centered_state(
                            components::StateIcon::Error,
                            "Could not inspect file",
                            error,
                            None,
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
                } else if self.core.discovery.ready().is_some() {
                    let (body, actions) =
                        self.operation_form(active_operation, palette, window, cx);
                    (header, body, actions)
                } else {
                    (header, self.discovery_view(palette, window, cx), div())
                }
            }
            NavigationState::BatchSetup => {
                let interactive = self.can_navigate();
                let mut add = Button::new("batch-add-files", "Add files", Tone::Standard);
                add.alternate_labels = &["Add files"];
                if self.file_dialog.is_pending() {
                    add.state = ActionState::Busy;
                } else if self.can_append_batch_files() {
                    add.state = ActionState::Enabled(self.shortcut_click(
                        Command::OpenFiles,
                        cx,
                        |root, window, cx| {
                            window.focus(&root.batch_add_focus, cx);
                            root.add_batch_files(window, cx);
                        },
                    ));
                }
                let add = add.render(palette, window);
                let add = if self.can_append_batch_files() {
                    add.track_focus(&self.batch_add_focus)
                } else {
                    add
                };
                let identity = shell::header_row(
                    Some(back.render_icon(components::IconRole::Back, palette, window)),
                    "Batch setup",
                    TextRole::PageTitle,
                    None,
                    None,
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(ui_px(M.action_gap))
                        .child(add)
                        .child(queue.render(palette, window)),
                    palette,
                );
                if let Some(batch) = self.core.batch_setup.as_ref() {
                    for item in &batch.items {
                        if item.can_edit() {
                            self.batch_item_focus
                                .entry(item.id)
                                .or_insert_with(|| cx.focus_handle().tab_stop(true).tab_index(0));
                        }
                    }
                    let selector =
                        components::selector(Operation::ALL.into_iter().enumerate().map(
                            |(index, operation)| {
                                let mut button = Button::new(
                                    operation.label(),
                                    operation.label(),
                                    Tone::Standard,
                                );
                                if interactive {
                                    let select = self.shortcut_click(
                                        Command::for_operation(operation),
                                        cx,
                                        move |root, window, cx| {
                                            root.request_batch_operation(operation, window, cx);
                                        },
                                    );
                                    button.state = if operation == batch.operation {
                                        ActionState::Selected(select)
                                    } else {
                                        ActionState::Enabled(select)
                                    };
                                }
                                self.render_operation_button(button, operation, palette, window)
                                    .when(interactive, |button| {
                                        button.track_focus(&self.batch_operation_focus[index])
                                    })
                            },
                        ));
                    let mut defaults =
                        Button::new("batch-defaults", "Edit shared settings", Tone::Standard);
                    let can_configure = interactive && batch.can_configure();
                    if can_configure {
                        defaults.state =
                            ActionState::Enabled(Box::new(cx.listener(|root, _, window, cx| {
                                if root.can_navigate()
                                    && root.core.begin_batch_edit(
                                        crate::app::batch::BatchEditTarget::Defaults,
                                    )
                                {
                                    root.invalidate_drag();
                                    window.focus(&root.focus, cx);
                                    cx.notify();
                                }
                            })));
                    }
                    let defaults = defaults
                        .render_leading_icon(components::IconRole::Edit, palette, window)
                        .when(can_configure, |button| {
                            button.track_focus(&self.batch_defaults_focus)
                        });
                    let start_now = self.core.process_now_allowed();
                    let can_enqueue = interactive && batch.can_enqueue();
                    let action_state = |start| {
                        if can_enqueue && start {
                            ActionState::Enabled(self.shortcut_click(
                                Command::Start,
                                cx,
                                |root, window, cx| root.enqueue_batch(true, window, cx),
                            ))
                        } else if can_enqueue {
                            ActionState::Enabled(Box::new(cx.listener(|root, _, window, cx| {
                                root.enqueue_batch(false, window, cx);
                            })))
                        } else {
                            ActionState::Disabled
                        }
                    };
                    let enqueue = batch::submission_button(
                        batch,
                        false,
                        !start_now,
                        action_state(false),
                        palette,
                        window,
                    )
                    .when(can_enqueue, |button| {
                        button.track_focus(&self.batch_submit_focus)
                    });
                    let start = start_now.then(|| {
                        batch::submission_button(
                            batch,
                            true,
                            true,
                            action_state(true),
                            palette,
                            window,
                        )
                        .when(can_enqueue, |button| {
                            button.track_focus(&self.batch_start_focus)
                        })
                    });
                    let toolbar = div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(ui_px(M.related))
                        .child(selector)
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .justify_end()
                                .items_center()
                                .gap(ui_px(M.action_gap))
                                .ml_auto()
                                .child(defaults)
                                .child(enqueue)
                                .children(start),
                        );
                    (
                        shell::header(identity, Some(toolbar), palette),
                        batch::body(
                            batch,
                            interactive,
                            palette,
                            window,
                            |id| {
                                (
                                    ActionState::Enabled(Box::new(cx.listener(
                                        move |root, _, window, cx| {
                                            if root.can_navigate()
                                                && root.core.begin_batch_edit(
                                                    crate::app::batch::BatchEditTarget::Item(id),
                                                )
                                            {
                                                root.invalidate_drag();
                                                root.resume_frame_position(cx);
                                                window.focus(&root.focus, cx);
                                                cx.notify();
                                            }
                                        },
                                    ))),
                                    self.batch_item_focus.get(&id).cloned(),
                                )
                            },
                            |id| {
                                ActionState::Enabled(Box::new(cx.listener(
                                    move |root, _, _, cx| {
                                        if !root.can_navigate()
                                            || root.core.navigation() != NavigationState::BatchSetup
                                        {
                                            return;
                                        }
                                        root.core.toggle_batch_item(id);
                                        cx.notify();
                                    },
                                )))
                            },
                        ),
                        div(),
                    )
                } else {
                    (
                        shell::header(identity, None, palette),
                        components::centered_state(
                            components::StateIcon::Unavailable,
                            "No batch",
                            "Return to file selection and choose multiple files.",
                            None,
                            palette,
                        ),
                        div(),
                    )
                }
            }
            NavigationState::Queue { .. } => {
                let ids: HashSet<_> = self
                    .core
                    .queue
                    .scheduler()
                    .waiting_jobs()
                    .map(|job| job.id())
                    .collect();
                self.waiting_focus.retain(|(id, _), _| ids.contains(id));
                for id in ids {
                    for action in WaitingAction::ALL {
                        self.waiting_focus
                            .entry((id, action))
                            .or_insert_with(|| cx.focus_handle().tab_stop(true).tab_index(0));
                    }
                }
                let finished_ids: HashSet<_> = self
                    .core
                    .queue
                    .scheduler()
                    .jobs()
                    .iter()
                    .filter(|job| job.state().is_terminal())
                    .map(|job| job.id())
                    .collect();
                self.finished_focus
                    .retain(|(id, _), _| finished_ids.contains(id));
                for job in self
                    .core
                    .queue
                    .scheduler()
                    .jobs()
                    .iter()
                    .filter(|job| job.state().is_terminal())
                {
                    for action in FinishedAction::ALL
                        .into_iter()
                        .filter(|action| action.allows(job))
                    {
                        self.finished_focus
                            .entry((job.id(), action))
                            .or_insert_with(|| cx.focus_handle().tab_stop(true).tab_index(0));
                    }
                }
                let pending_entries = self
                    .core
                    .queue
                    .pending_entry_rows(self.core.discovery.upscale_capabilities());
                let cancelled_entries = self.core.queue.cancelled_entry_rows();
                let has_finished = !finished_ids.is_empty() || !cancelled_entries.is_empty();
                let bulk_edit_groups = self.core.queue.bulk_edit_groups();
                let pending_entry_ids: HashSet<_> =
                    pending_entries.iter().map(|entry| entry.id).collect();
                self.pending_entry_focus
                    .retain(|(id, _), _| pending_entry_ids.contains(id));
                for entry in &pending_entries {
                    for action in WaitingAction::ALL {
                        self.pending_entry_focus
                            .entry((entry.id, action))
                            .or_insert_with(|| cx.focus_handle().tab_stop(true).tab_index(0));
                    }
                }
                let mut add = Button::new("queue-add-files", "Add files", Tone::Standard);
                if self.file_dialog.is_pending() {
                    add.state = ActionState::Busy;
                } else if self.can_add_queue_files() {
                    add.state = ActionState::Enabled(self.shortcut_click(
                        Command::OpenFiles,
                        cx,
                        |root, window, cx| {
                            root.add_queue_files(window, cx);
                        },
                    ));
                }
                let add_width = add.measured_width(window);
                let add = add.render(palette, window).w(add_width);
                let add = if self.can_add_queue_files() {
                    add.track_focus(&self.open_focus)
                } else {
                    add
                };
                let scheduler = self.core.queue.scheduler();
                let controls = self.queue_controls();
                let mut primary =
                    Button::new("queue-primary", controls.primary_label, Tone::Primary);
                primary.alternate_labels = &[
                    "Start processing",
                    "Start queue",
                    "Stop queue",
                    "Stop after current",
                ];
                if let Some(action) = controls.primary.filter(|_| self.can_navigate()) {
                    let command = match action {
                        QueueAction::Start => Command::Start,
                        QueueAction::StopAfterCurrent => Command::StopAfterCurrent,
                        _ => unreachable!("queue primary action"),
                    };
                    primary.state = ActionState::Enabled(self.shortcut_click(
                        command,
                        cx,
                        move |root, _, cx| {
                            root.dispatch_queue_action(action, None, cx);
                        },
                    ));
                }
                let primary = primary.render(palette, window);
                let primary = if let Some(reason) = controls.start_blocker.as_deref() {
                    components::with_tooltip(primary, reason, palette)
                } else {
                    primary
                };
                let active_cancel = scheduler.active_job().map(|id| {
                    let mut cancel =
                        Button::new(("cancel-active", id.get()), "Cancel job", Tone::Standard);
                    if controls.cancel_job == Some(id) && self.can_navigate() {
                        cancel.state = ActionState::Enabled(Box::new(cx.listener(
                            move |root, _, window, cx| {
                                root.request_queue_confirmation(
                                    QueueAction::CancelCurrent,
                                    Some(id),
                                    window,
                                    cx,
                                );
                            },
                        )));
                    }
                    let cancel = cancel.render(palette, window);
                    if controls.cancel_job == Some(id) && self.can_navigate() {
                        cancel.track_focus(&self.active_cancel_focus)
                    } else {
                        cancel
                    }
                });
                let mut cancel_queue =
                    Button::new("cancel-queue", "Cancel queue", Tone::Destructive);
                if controls.cancel_queue && self.can_navigate() {
                    cancel_queue.state =
                        ActionState::Enabled(Box::new(cx.listener(|root, _, window, cx| {
                            window.focus(&root.queue_cancel_focus, cx);
                            root.request_queue_confirmation(
                                QueueAction::CancelQueue,
                                None,
                                window,
                                cx,
                            );
                        })));
                }
                let cancel_queue = cancel_queue.render(palette, window);
                let cancel_queue = if controls.cancel_queue && self.can_navigate() {
                    cancel_queue.track_focus(&self.queue_cancel_focus)
                } else {
                    cancel_queue
                };
                let remove_all_available = self.core.queue.can_remove_all();
                let mut remove_all =
                    Button::new("queue-remove-all", "Remove all", Tone::Destructive);
                if remove_all_available && self.can_navigate() {
                    remove_all.state =
                        ActionState::Enabled(Box::new(cx.listener(|root, _, window, cx| {
                            window.focus(&root.queue_cancel_focus, cx);
                            root.request_queue_removal(None, window, cx);
                        })));
                }
                let remove_all = remove_all.render(palette, window);
                let remove_all = if remove_all_available && self.can_navigate() {
                    remove_all.track_focus(&self.queue_cancel_focus)
                } else {
                    remove_all
                };
                let mut clear = Button::new("clear-finished", "Clear finished", Tone::Standard);
                if has_finished && self.can_navigate() {
                    clear.state =
                        ActionState::Enabled(Box::new(cx.listener(|root, _, window, cx| {
                            root.request_queue_confirmation(
                                QueueAction::ClearFinished,
                                None,
                                window,
                                cx,
                            );
                        })));
                }
                let clear = clear
                    .render(palette, window)
                    .aria_description("Remove finished job records only. Output files are kept.");
                let clear = if has_finished && self.can_navigate() {
                    clear.track_focus(&self.clear_finished_focus)
                } else {
                    clear
                };
                let back = back.render_icon(components::IconRole::Back, palette, window);
                let back = if self.can_navigate() {
                    back.track_focus(&self.queue_back_focus)
                } else {
                    back
                };
                (
                    queue::header(
                        scheduler,
                        queue::HeaderState {
                            pending_entries: self.core.queue.pending_entry_count(),
                            cancelled_entries: cancelled_entries.len(),
                            back,
                            add,
                            scheduler_actions: components::selector(
                                (scheduler.pending_count() > 0 && !scheduler.can_edit())
                                    .then_some(cancel_queue)
                                    .into_iter()
                                    .chain(remove_all_available.then_some(remove_all))
                                    .chain(std::iter::once(primary)),
                            )
                            .justify_end(),
                            controls,
                        },
                        palette,
                        window,
                    ),
                    queue::body(
                        scheduler,
                        queue::BodyState {
                            pending_entries: &pending_entries,
                            cancelled_entries: &cancelled_entries,
                            bulk_edit_buttons: queue::bulk_edit_buttons(
                                &bulk_edit_groups,
                                palette,
                                window,
                                |operation| {
                                    if !self.can_navigate() {
                                        return (ActionState::Disabled, None);
                                    }
                                    let index = Operation::ALL
                                        .iter()
                                        .position(|candidate| *candidate == operation)
                                        .expect("bulk edit operation is supported");
                                    let state = ActionState::Enabled(Box::new(cx.listener(
                                        move |root, _, window, cx| {
                                            if root.can_navigate() {
                                                if root.core.begin_queue_bulk_edit(operation) {
                                                    root.invalidate_drag();
                                                    root.resume_frame_position(cx);
                                                    window.focus(&root.focus, cx);
                                                }
                                                cx.notify();
                                            }
                                        },
                                    )));
                                    (state, Some(self.queue_bulk_focus[index].clone()))
                                },
                            ),
                            active_cancel,
                            clear_finished: has_finished.then_some(clear),
                            action_error: self.core.queue_action_error.as_deref(),
                            expanded: self.expanded_failure,
                            row_error: self
                                .finished_error
                                .as_ref()
                                .map(|(id, error)| (*id, error.as_str())),
                        },
                        palette,
                        window,
                        |id, action| {
                            if !self.can_navigate() {
                                return (ActionState::Disabled, None);
                            }
                            let state = ActionState::Enabled(Box::new(cx.listener(
                                move |root, _, window, cx| {
                                    root.dispatch_waiting_action(id, action, window, cx);
                                },
                            )));
                            (state, self.waiting_focus.get(&(id, action)).cloned())
                        },
                        |id, action| {
                            if !self.can_navigate() {
                                return (ActionState::Disabled, None);
                            }
                            let state = ActionState::Enabled(Box::new(cx.listener(
                                move |root, _, window, cx| {
                                    root.dispatch_pending_action(id, action, window, cx);
                                },
                            )));
                            (state, self.pending_entry_focus.get(&(id, action)).cloned())
                        },
                        |id, action| {
                            if !self.can_navigate() {
                                return (ActionState::Disabled, None);
                            }
                            let state = ActionState::Enabled(Box::new(cx.listener(
                                move |root, _, window, cx| {
                                    root.dispatch_finished_action(id, action, window, cx);
                                },
                            )));
                            (state, self.finished_focus.get(&(id, action)).cloned())
                        },
                    ),
                    div(),
                )
            }
            NavigationState::Settings { .. } => (
                self.settings_header(
                    back.render_icon(components::IconRole::Back, palette, window),
                    palette,
                ),
                match self.settings_page {
                    SettingsPage::Appearance => self.settings_surface(palette, window, cx),
                    SettingsPage::Interface => self.interface_surface(palette, window, cx),
                    SettingsPage::Shortcuts => self.shortcuts_surface(palette, window, cx),
                    SettingsPage::Operations => {
                        self.operation_defaults_surface(palette, window, cx)
                    }
                },
                div(),
            ),
            NavigationState::QueueEdit { .. } => {
                let edit = self.core.queue_edit();
                let subtitle = edit.map(|edit| {
                    let presentation = super::workspace::WorkspacePresentation::with_metadata(
                        &edit.media,
                        self.core.settings.interface.show_source_metadata,
                    );
                    match presentation.metadata {
                        Some(metadata) => format!("{} · {metadata}", presentation.file_name),
                        None => presentation.file_name,
                    }
                });
                let header = shell::header(
                    shell::header_row(
                        Some(back.render_icon(components::IconRole::Back, palette, window)),
                        "Edit settings",
                        TextRole::PageTitle,
                        subtitle,
                        None,
                        div(),
                        palette,
                    ),
                    edit.map(|edit| {
                        div()
                            .flex()
                            .items_center()
                            .child(components::heading(edit.active_operation.label()))
                    }),
                    palette,
                );
                if let Some(operation) = edit.map(|edit| edit.active_operation) {
                    let (body, actions) = self.operation_form(operation, palette, window, cx);
                    (header, body, actions)
                } else {
                    let mut cancel = Button::new(
                        "cancel-queue-edit",
                        super::CANCEL_QUEUE_EDIT_LABEL,
                        Tone::Standard,
                    );
                    if self.can_navigate() {
                        cancel.state =
                            ActionState::Enabled(Box::new(cx.listener(|root, _, window, cx| {
                                root.finish_queue_edit(false, window, cx)
                            })));
                    }
                    (
                        header,
                        components::centered_state(
                            components::StateIcon::Unavailable,
                            "Job editor unavailable",
                            "Return to Queue and choose a waiting job.",
                            None,
                            palette,
                        ),
                        components::action_bar(palette, [cancel.render(palette, window)]),
                    )
                }
            }
            NavigationState::BatchEdit => {
                let edit = self.core.active_batch_editor();
                let shared = self.core.shared_defaults_editor().is_some();
                let bulk_summary = self.core.queue_bulk_edit_summary();
                let operation = edit.map(|edit| edit.active_operation);
                let subtitle = bulk_summary
                    .map(|summary| {
                        format!(
                            "{} compatible files · {}",
                            summary.total,
                            summary.operation.label()
                        )
                    })
                    .or_else(|| {
                        edit.filter(|_| !shared).map(|edit| {
                            let presentation =
                                super::workspace::WorkspacePresentation::with_metadata(
                                    &edit.media,
                                    self.core.settings.interface.show_source_metadata,
                                );
                            match presentation.metadata {
                                Some(metadata) => {
                                    format!("{} · {metadata}", presentation.file_name)
                                }
                                None => presentation.file_name,
                            }
                        })
                    });
                let header = shell::header(
                    shell::header_row(
                        Some(back.render_icon(components::IconRole::Back, palette, window)),
                        if bulk_summary.is_some() {
                            "Edit all"
                        } else if shared {
                            "Edit shared settings"
                        } else {
                            "Edit settings"
                        },
                        TextRole::PageTitle,
                        subtitle,
                        None,
                        div(),
                        palette,
                    ),
                    operation.map(|operation| div().child(components::heading(operation.label()))),
                    palette,
                );
                let (body, actions) = if shared {
                    self.shared_defaults_form(palette, window, cx)
                } else if let Some(operation) = operation {
                    self.operation_form(operation, palette, window, cx)
                } else {
                    (
                        components::centered_state(
                            components::StateIcon::Unavailable,
                            "Item editor unavailable",
                            "Return to Batch setup and choose a file.",
                            None,
                            palette,
                        ),
                        div(),
                    )
                };
                (header, body, actions)
            }
        };
        let scheduler = self.core.queue.scheduler();
        let progress = queue_progress_state(
            scheduler.run_state(),
            scheduler.is_running(),
            scheduler.cancellation_pending(),
            scheduler
                .active_progress()
                .and_then(|progress| progress.fraction),
        );
        // Queue owns its actions and progress in the header and job sections.
        // Settings and Batch setup need no footer when the queue is idle.
        let footer = if matches!(route, NavigationState::Queue { .. })
            || (matches!(
                route,
                NavigationState::Settings { .. } | NavigationState::BatchSetup
            ) && progress == ProgressState::Idle)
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
        let body = if matches!(self.exit, ExitState::Open | ExitState::Confirming) {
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
                    .then(|| self.core.source.error())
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
                .children(self.settings_error.as_ref().map(|error| {
                    let mut feedback = div()
                        .flex()
                        .flex_col()
                        .gap(ui_px(M.related))
                        .child(components::inline_message(error.clone(), palette));
                    if self.settings_dirty && !self.file_dialog.is_pending() {
                        let mut retry = Button::new(
                            "retry-settings",
                            "Retry saving preferences",
                            Tone::Standard,
                        );
                        retry.state =
                            ActionState::Enabled(Box::new(cx.listener(|root, _, _, cx| {
                                root.persist_settings();
                                cx.notify();
                            })));
                        feedback = feedback.child(retry.render(palette, window));
                    }
                    feedback
                }));
            let entrance = self.entrance.sample(
                SurfaceKey::current(&self.core),
                Instant::now(),
                super::design::effective_motion().surface_ms,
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
                    NavigationState::BatchSetup => self.batch_whole_page_scroll.clone(),
                    NavigationState::Settings { .. } => self.settings_whole_page_scroll.clone(),
                    _ => self.whole_page_scroll.clone(),
                },
                match route {
                    NavigationState::BatchSetup => &self.batch_scroll,
                    NavigationState::Settings { .. } => &self.settings_scroll,
                    _ => &self.page_scroll,
                },
                entrance,
                overlay,
            )
        } else {
            self.entrance.settle();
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
                    | NavigationState::BatchSetup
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
        if self.can_navigate() && matches!(route, NavigationState::Settings { .. }) {
            let back = self.shortcut_actions.borrow().get(&Command::Back).cloned();
            if let Some(back) = back {
                self.shortcut_actions
                    .borrow_mut()
                    .insert(Command::Settings, back);
            }
        }
        let queue_drop_target = matches!(route, NavigationState::Queue { .. });
        let valid_drag = self.can_drop_files() && self.external_drop.is_current(&self.core);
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
                if super::shortcuts::plain_space(event) {
                    if !event.is_held {
                        root.shortcut_space_down = false;
                    }
                    // Capture Space before a focused modal button records it
                    // as an activation. Enter remains available for actions.
                    if root.exit == ExitState::Open
                        && root.pending_batch_operation.is_none()
                        && root.bulk_edit_confirmation.is_none()
                        && root.queue_confirmation.is_none()
                        && root.queue_removal.is_none()
                        && root.theme_remove_id.is_none()
                        && matches!(root.shortcut_edit, Some(ShortcutEdit::Capture { .. }))
                    {
                        root.shortcut_space_down = true;
                        root.handle_shortcut_edit_key(event, window, cx);
                    }
                }
            }))
            .capture_key_up(cx.listener(|root, event: &gpui::KeyUpEvent, _, cx| {
                if event.keystroke.key == "space" && std::mem::take(&mut root.shortcut_space_down) {
                    cx.stop_propagation();
                }
            }))
            .on_key_down(cx.listener(|root, event: &gpui::KeyDownEvent, window, cx| {
                if root.pending_batch_operation.is_some()
                    || root.exit == ExitState::Confirming
                    || root.bulk_edit_confirmation.is_some()
                    || root.queue_confirmation.is_some()
                    || root.queue_removal.is_some()
                    || root.theme_remove_id.is_some()
                {
                    if event.keystroke.key == "escape" {
                        if root.pending_batch_operation.is_some() {
                            root.resolve_batch_operation(false, window, cx);
                        } else if root.bulk_edit_confirmation.is_some() {
                            root.resolve_bulk_edit_confirmation(false, window, cx);
                        } else if root.exit == ExitState::Confirming {
                            root.dismiss_close(window, cx);
                        } else if root.queue_removal.is_some() {
                            root.resolve_queue_removal(false, window, cx);
                        } else if root.theme_remove_id.is_some() {
                            root.resolve_theme_removal(false, window, cx);
                        } else {
                            root.resolve_queue_confirmation(false, window, cx);
                        }
                        cx.stop_propagation();
                    } else if event.keystroke.key == "tab"
                        && !event.keystroke.modifiers.control
                        && !event.keystroke.modifiers.alt
                        && !event.keystroke.modifiers.platform
                    {
                        root.confirmation_modal.cycle_focus(window, cx);
                        cx.stop_propagation();
                    }
                } else if root.shortcut_edit.is_some() {
                    root.handle_shortcut_edit_key(event, window, cx);
                } else if event.keystroke.key == "tab"
                    && !event.keystroke.modifiers.control
                    && !event.keystroke.modifiers.alt
                    && !event.keystroke.modifiers.platform
                {
                    if event.keystroke.modifiers.shift {
                        window.focus_prev(cx);
                    } else {
                        window.focus_next(cx);
                    }
                    cx.stop_propagation();
                } else {
                    root.dispatch_shortcut(event, window, cx);
                }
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
                    .children(if self.exit == ExitState::Confirming {
                        Some(self.exit_confirmation_view(palette, window, cx))
                    } else if self.bulk_edit_confirmation.is_some() {
                        Some(self.bulk_edit_confirmation_view(palette, window, cx))
                    } else if self.queue_removal.is_some() {
                        Some(self.queue_removal_view(palette, window, cx))
                    } else if self.queue_confirmation.is_some() {
                        Some(self.queue_confirmation_view(palette, window, cx))
                    } else if let Some(id) = &self.theme_remove_id {
                        Some(self.theme_removal_view(id, palette, window, cx))
                    } else if self.shortcut_edit.is_some() {
                        self.shortcut_edit_view(palette, window, cx)
                    } else {
                        self.pending_batch_operation.map(|operation| {
                            self.batch_operation_view(operation, palette, window, cx)
                        })
                    }),
            )
            .border(px(M.rule))
            .border_color(rgba(palette.chrome_fill()))
            .on_file_drop_exit(cx.listener(|root, _, _, cx| {
                root.external_drop.reset();
                cx.notify();
            }))
            .on_drag_move::<ExternalPaths>(cx.listener(
                |root, event: &gpui::DragMoveEvent<ExternalPaths>, _, cx| {
                    let allowed = root.can_drop_files() && !event.drag(cx).paths().is_empty();
                    if root.external_drop.observe(&root.core, allowed) {
                        cx.notify();
                    }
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

fn native_window_appearance(theme: ThemePreference) -> Option<WindowAppearance> {
    match theme {
        ThemePreference::Dark => Some(WindowAppearance::Dark),
        ThemePreference::Light => Some(WindowAppearance::Light),
        ThemePreference::System => None,
    }
}

fn open_root(cx: &mut App) -> Result<(), String> {
    let fonts = cx.text_system();
    fonts
        .add_fonts(vec![
            Cow::Borrowed(include_bytes!("../../assets/fonts/Geist-Variable.ttf").as_slice()),
            Cow::Borrowed(include_bytes!("../../assets/fonts/FiraCode-Regular.ttf").as_slice()),
        ])
        .map_err(|error| format!("Could not register Apollo's fonts: {error:#}"))?;
    for (family, weight) in [
        (FONT_FAMILY, 400),
        (FONT_FAMILY, 500),
        (FONT_FAMILY, 600),
        (WORDMARK_FAMILY, 400),
    ] {
        if !super::design::gpui_resolves_face(fonts, family, weight) {
            return Err(format!(
                "The bundled {family} font weight {weight} could not be resolved."
            ));
        }
    }
    let (settings_path, preferences, settings_error) = match settings::settings_path() {
        Ok(path) => {
            let (preferences, error) = AppSettings::load(&path);
            (Some(path), preferences, error)
        }
        Err(error) => (None, AppSettings::default(), Some(error)),
    };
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
    let (min_width, min_height) = MINIMUM_CONTENT_DIMENSIONS;
    let mut icon_result = Ok(());
    let mut owner = None;
    let handle = cx
        .open_window(
            WindowOptions {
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
            |window, cx| {
                icon_result = native::set_application_icon(window);
                owner = WindowOwner::from_window(window).ok();
                cx.new(|cx| ApolloRoot::new(window, cx, settings_path, preferences, settings_error))
            },
        )
        .map_err(|error| format!("Could not open Apollo's window: {error:#}"))?;
    icon_result?;
    // Native positioning sends synchronous WM_MOVE/WM_SIZE messages. Run outside
    // the current App borrow so GPUI can settle its viewport and bounds observers.
    if let Some(owner) = owner {
        cx.spawn(async move |cx| {
            let Ok(always_on_top) = handle.update(cx, |root, _, _| {
                root.core.settings.interface.window.always_on_top
            }) else {
                return;
            };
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
            let _ = handle.update(cx, |root, window, cx| {
                if topmost_error.is_some() {
                    root.core.settings.interface.window.always_on_top = false;
                }
                root.window_preference_error = topmost_error.or(placement_error);
                root.schedule_window_geometry_save(window, cx);
                cx.notify();
            });
        })
        .detach();
    }
    cx.activate(true);
    Ok(())
}

pub fn run() -> ExitCode {
    let failed = Rc::new(Cell::new(false));
    let startup_failed = Rc::clone(&failed);
    gpui_platform::application()
        .with_assets(super::icons::Assets)
        .run(move |cx: &mut App| {
            // Respect the OS text-smoothing preference instead of forcing ClearType.
            cx.set_text_rendering_mode(TextRenderingMode::PlatformDefault);
            cx.set_reduce_motion(native::reduce_motion());
            cx.on_window_closed(|cx, _window_id| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();

            if let Err(error) = open_root(cx) {
                startup_failed.set(true);
                native::report_startup_error(&error);
                cx.quit();
            }
        });
    if failed.get() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        app::discovery::MediaToolsDiscovery,
        media::{
            intake::MediaLoadStart,
            probe::{MediaProbeError, parse_ffprobe_json},
            tools::{MediaTools, MediaToolsError},
        },
        queue::QueueRunState,
    };
    use std::{sync::mpsc, time::Duration};

    #[test]
    fn landing_discovery_failure_retry_and_base_readiness() {
        let mut core = Application::default();
        let (wake, wakes) = mpsc::channel();
        assert!(core.discovery.start_with(
            || panic!("failed path discovery must not start a worker"),
            || Err(MediaToolsError::MissingFfprobe),
            |_| unreachable!()
        ));
        let timeout = Duration::from_secs(10);
        assert_eq!(landing_content(&core), LandingContent::ToolsUnavailable);
        let (release, gate) = mpsc::channel();
        assert!(core.discovery.start_with(
            move || {
                let _ = wake.send(());
            },
            || Ok(MediaTools::new("ffmpeg", "ffprobe")),
            move |_| {
                gate.recv_timeout(timeout).unwrap();
                Default::default()
            }
        ));
        assert!(
            core.discovery.is_pending(),
            "encoder discovery is independent of base readiness"
        );
        assert_eq!(landing_content(&core), LandingContent::Ready);
        release.send(()).unwrap();
        wakes.recv_timeout(timeout).unwrap();
        assert!(core.poll_background(|| panic!("idle queue must not launch")));
        assert!(!core.discovery.is_pending());
        assert_eq!(landing_content(&core), LandingContent::Ready);
    }

    #[test]
    fn initial_inspection_reveals_only_accepted_results_and_recovers_after_failure_or_cancel() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("source.mkv");
        std::fs::write(&path, b"media fixture").unwrap();
        let mut core = Application::default();
        core.discovery = MediaToolsDiscovery::with_state(MediaToolsState::Ready(MediaTools::new(
            "ffmpeg", "ffprobe",
        )));
        for outcome in ["failure", "cancel", "success"] {
            let Some(MediaLoadStart::Probe(request)) = core.source.begin_load(
                &path,
                core.settings.operations,
                core.settings.output_seed(),
            ) else {
                panic!("expected a fresh probe")
            };
            let (sender, receiver) = mpsc::sync_channel(1);
            core.source.attach_inspection(request, receiver);
            assert_eq!(landing_content(&core), LandingContent::Inspecting);
            assert!(core.source.current().is_none());
            match outcome {
                "failure" => {
                    sender
                        .send(Err(MediaProbeError::LaunchFailed(
                            std::io::ErrorKind::NotFound,
                        )))
                        .unwrap();
                    assert!(core.poll_background(|| panic!("idle queue must not launch")));
                    assert!(core.source.error().is_some());
                }
                "cancel" => {
                    core.close_source();
                    let media = parse_ffprobe_json(
                        &path,
                        include_bytes!("../../tests/fixtures/ffprobe/complete_inventory.json"),
                    )
                    .unwrap();
                    assert!(sender.send(Ok(media)).is_err());
                    assert!(!core.poll_background(|| panic!("idle queue must not launch")));
                    assert!(core.source.current().is_none());
                }
                _ => {
                    let media = parse_ffprobe_json(
                        &path,
                        include_bytes!("../../tests/fixtures/ffprobe/complete_inventory.json"),
                    )
                    .unwrap();
                    sender.send(Ok(media)).unwrap();
                    assert!(core.poll_background(|| panic!("idle queue must not launch")));
                    assert!(matches!(
                        core.navigation(),
                        NavigationState::SourceWorkspace { .. }
                    ));
                    assert_eq!(core.source.current().unwrap().path, path);
                }
            }
            assert_eq!(landing_content(&core), LandingContent::Ready);
        }
    }

    #[test]
    fn queue_indicator_follows_active_work_not_pending_count_or_last_progress() {
        let stale = Some(0.5);
        assert_eq!(
            queue_progress_state(QueueRunState::Stopped, false, false, stale),
            ProgressState::Idle
        );
        assert_eq!(
            queue_progress_state(QueueRunState::Running, false, false, stale),
            ProgressState::Waiting("Waiting to process queue")
        );
        for fraction in [None, Some(0.42)] {
            assert_eq!(
                queue_progress_state(QueueRunState::Running, true, false, fraction),
                ProgressState::Active {
                    label: "Processing queue",
                    fraction
                }
            );
            assert_eq!(
                queue_progress_state(QueueRunState::Stopped, true, true, fraction),
                ProgressState::Active {
                    label: "Cancelling queue job",
                    fraction
                }
            );
        }
        assert_eq!(
            queue_progress_state(QueueRunState::Running, true, false, Some(1.)),
            ProgressState::Active {
                label: "Finalizing queue job",
                fraction: None
            }
        );
        assert_eq!(
            queue_progress_state(QueueRunState::Stopped, false, false, None),
            ProgressState::Idle
        );
    }
}

//! GPUI application root, feature composition and native window startup.

mod appearance;
#[path = "audio_extract/form.rs"]
mod audio_extract_form;
#[path = "audio_mix/form.rs"]
mod audio_mix_form;
mod bulk_edit;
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
use bulk_edit::BulkEditPresentation;
use intake::IntakeState;
use lifecycle::{ExitState, ForegroundLifecycle};
use navigation::ShellState;
use operation_form::OperationPresentation;
use queue_view::{QueuePresentation, queue_progress_state};
use settings_view::SettingsPresentation;
use upscale_form::UpscalePresentation;

use std::{cell::Cell, rc::Rc, time::Instant};

use gpui::{
    App, Bounds, Context, ExternalPaths, FocusHandle, Task, TitlebarOptions, Window,
    WindowBackgroundAppearance, WindowBounds, WindowOptions, div, prelude::*, px, rgba, size,
};

use crate::platform::native::{self, WindowOwner};
use app_core::app::{Application, NavigationState, Operation, background};
use app_core::settings::shortcuts::Command;
use app_core::settings::{self, AppSettings};

use super::{file_intake, shell, title_bar};
use ::ui::{
    components::{self, ActionState, Button, ConfirmationModal, ProgressState, Tone},
    design::{METRICS as M, Palette, TextRole, ui_px},
    motion::SmoothScroll,
};

struct FramePositionControls {
    session: u64,
    input: gpui::Entity<::ui::text_input::TextInput>,
    scrubber: gpui::Entity<super::frame_position::Scrubber>,
    step: gpui::Entity<::ui::dropdown::Dropdown>,
    custom_step: gpui::Entity<::ui::text_input::TextInput>,
    custom_text: String,
    _subscriptions: [gpui::Subscription; 7],
}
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
    previous_focus: Option<FocusHandle>,
    queue_ui: QueuePresentation,
    bulk_ui: BulkEditPresentation,
    open_focus: FocusHandle,
    operation_ui: OperationPresentation,
    confirmation_modal: ConfirmationModal,
    page_scroll: SmoothScroll,
    mixer_controls: Option<MixerControls>,
    upscale_ui: UpscalePresentation,
    frame_controls: Option<FramePositionControls>,
    frame_preview: super::frame_preview::view::PreviewSurface,
    frame_deadline: Option<(Instant, Task<()>)>,
    intake: IntakeState,
    lifecycle: ForegroundLifecycle,
}

impl ApolloRoot {
    fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        settings_file: SettingsFile,
        preferences: AppSettings,
    ) -> Self {
        let lifecycle = ForegroundLifecycle::new(window, cx);
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let appearance = AppearanceState::new(&preferences, settings_file.path(), cx);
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
            frame_preview: Default::default(),
            frame_controls: None,
            frame_deadline: None,
            operation_ui: OperationPresentation::new(cx),
            focus,
            whole_page_scroll: Rc::new(Cell::new(true)),
            dialog_focus: cx.focus_handle().tab_stop(true).tab_index(0),
            retry_focus: cx.focus_handle().tab_stop(true).tab_index(0),
            previous_focus: None,
            queue_ui: QueuePresentation::new(cx),
            bulk_ui: BulkEditPresentation::default(),
        };
        root.install_appearance_observers(window, cx);
        root.install_window_geometry_observer(window, cx);
        root.retry_discovery();
        Self::install_close_handler(window, cx);
        root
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
                background::notify(&self.lifecycle.wake);
                return None;
            }
            let timer = cx
                .background_executor()
                .timer(deadline.saturating_duration_since(now));
            let wake = self.lifecycle.wake.clone();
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
            frame_capture::{format_duration, parse_custom_step, scrubber_maximum},
            frame_position::{Scrubbed, Scrubber},
        };
        use ::media::frame_capture::{
            frame_index::{FrameDirection, FrameStep},
            model::FramePosition,
        };
        use ::ui::{
            dropdown::{Dropdown, Selected},
            text_input::{Changed, Settled, TextInput},
        };
        use app_core::app::frame_capture::PositionSettle;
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
        let text = editor.selection.timestamp_text().to_owned();
        let duration = media.duration;
        let value = editor
            .selection
            .displayed_position()
            .display_timestamp()
            .milliseconds();
        let valid = editor.selection.valid_position(media).is_some();
        let feedback = if valid {
            None
        } else {
            Some(
                match text.parse::<::media::frame_capture::model::FrameTimestamp>() {
                    Ok(timestamp) => ::media::frame_capture::validation::validate_frame_position(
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
        let playing = self.core.playback_active();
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
        let tools_ready = self.core.discovery().ready().is_some();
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
            } else if !editor.has_source_identity() {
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
                        let wake = root.lifecycle.wake.clone();
                        if root.core.request_frame_step(
                            session,
                            direction,
                            amount,
                            Instant::now(),
                            move || background::notify(&wake),
                        ) {
                            background::notify(&root.lifecycle.wake);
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
            let input = cx.new(|cx| {
                TextInput::new_settled_text(text.clone(), "Current timestamp", window, cx)
            });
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
                        && (root.core.playback_active()
                            || root.frame_position_committed(session, cx))
                    {
                        let wake = root.lifecycle.wake.clone();
                        if root
                            .core
                            .toggle_frame_playback(session, Instant::now(), move || {
                                background::notify(&wake)
                            })
                        {
                            background::notify(&root.lifecycle.wake);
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
        let preview_width = (f32::from(shell::content_width(window)) / ::ui::design::zoom_scale()
            - M.related)
            .max(1.);
        let preview_size =
            super::layout::live_preview_size(preview_width, [width as usize, height as usize]);
        let busy = if self.core.copy_active() {
            Some(
                if editor.copy_status == app_core::app::frame_capture::FrameCopyStatus::Copying {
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
            editor.selection.valid_position(media),
            [
                preview_size[0].max(minimum_width).min(preview_width),
                preview_size[1].max(minimum_height),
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
        expected: ::media::frame_capture::frame_index::FrameStep,
        cx: &App,
    ) -> bool {
        use ::media::frame_capture::frame_index::FrameStep;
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

    fn frame_position_committed(&self, session: u64, cx: &App) -> bool {
        self.frame_controls.as_ref().is_some_and(|controls| {
            controls.session == session && !controls.input.read(cx).composing()
        })
    }

    fn frame_fields_ready(&self, session: u64, cx: &App) -> bool {
        self.frame_position_committed(session, cx)
            && self.core.frame_context().is_some_and(|(media, editor)| {
                editor.session_id == session
                    && !self.core.playback_active()
                    && editor.pending_step.is_none()
                    && editor.selection.can_capture(media)
            })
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
        let accepted = if self.core.is_closing() || self.core.discovery().ready().is_none() {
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
        self.retire_operation_controls();
        self.retire_bulk_edit_controls();
        self.retire_mixer_controls();
        self.retire_upscale_controls();
        self.reset_drop_if_inactive(cx);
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
                    LandingContent::ToolsUnavailable => self.discovery_view(palette, window, cx),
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
            NavigationState::BatchEdit => self.render_bulk_edit(back, palette, window, cx),
        };
        let scheduler = self.core.queue().scheduler();
        let progress = queue_progress_state(
            scheduler.run_state(),
            scheduler.is_running(),
            scheduler.cancellation_pending(),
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
                    } else if self.bulk_ui.has_confirmation() {
                        Some(self.bulk_edit_confirmation_view(palette, window, cx))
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
    let (opening, display_id, work, placement) = cx.update(|cx| {
        ::ui::icons::register_fonts(cx.text_system())?;
        let (settings_file, preferences) = SettingsFile::load(settings::settings_path());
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
            move |window, cx| cx.new(|cx| ApolloRoot::new(window, cx, settings_file, preferences)),
        );
        Ok::<_, String>((opening, display_id, work, placement))
    })?;
    let handle = opening
        .await
        .map_err(|error| format!("Could not open Apollo's window: {error:#}"))?;
    let (owner, always_on_top) = handle
        .update(cx, |root, window, _| {
            native::set_application_icon(window)?;
            Ok::<_, String>((
                WindowOwner::from_window(window).ok(),
                root.core.settings().interface.window.always_on_top,
            ))
        })
        .map_err(|error| format!("Could not initialize Apollo's window: {error:#}"))??;
    // Native positioning sends synchronous WM_MOVE/WM_SIZE messages. Run outside
    // the current App borrow so GPUI can settle its viewport and bounds observers.
    if let Some(owner) = owner {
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
            root.settle_startup_window_preferences(placement_error, topmost_error, window, cx);
        });
    }
    cx.update(|cx| cx.activate(true));
    Ok(())
}

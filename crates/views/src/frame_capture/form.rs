//! Native Frame Capture controls, preview presentation and deadline coordination.
use super::ApolloRoot;
use crate::{platform::native::WindowOwner, shell};
use ::ui::{
    components::{self, ActionState, Button, Tone},
    design::{METRICS as M, Palette, TextRole, ui_px},
};
use app_core::app::{Application, background};
use app_core::settings::shortcuts::Command;
use gpui::{App, Context, Task, Window, div, prelude::*, rgba};
use std::time::Instant;

struct FramePositionControls {
    session: u64,
    input: gpui::Entity<::ui::text_input::TextInput>,
    scrubber: gpui::Entity<crate::frame_position::Scrubber>,
    step: gpui::Entity<::ui::dropdown::Dropdown>,
    custom_step: gpui::Entity<::ui::text_input::TextInput>,
    custom_text: String,
    _subscriptions: [gpui::Subscription; 7],
}

#[derive(Default)]
pub(super) struct FrameCapturePresentation {
    controls: Option<FramePositionControls>,
    preview: crate::frame_preview::view::PreviewSurface,
    deadline: Option<(Instant, Task<()>)>,
}

impl FrameCapturePresentation {
    pub(super) fn sync_preview(&mut self, core: &Application, window: &mut Window) {
        let accepted = if core.is_closing() || core.discovery().ready().is_none() {
            None
        } else {
            core.frame_context().and_then(|(_, editor)| {
                editor
                    .preview
                    .retained_image()
                    .map(|(_, image)| (editor.session_id, image))
            })
        };
        self.preview.sync(accepted, window);
    }

    pub(super) fn clear_preview(&mut self, window: &mut Window) {
        self.preview.clear(window);
    }
}

impl ApolloRoot {
    fn arm_frame_deadline(&mut self, deadline: Option<Instant>, cx: &mut Context<Self>) {
        let now = Instant::now();
        if deadline.is_some_and(|deadline| {
            deadline > now
                && self
                    .frame_ui
                    .deadline
                    .as_ref()
                    .is_some_and(|(existing, _)| *existing == deadline)
        }) {
            return;
        }
        self.frame_ui.deadline = deadline.and_then(|deadline| {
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

    pub(super) fn resume_frame_position(&mut self, cx: &mut Context<Self>) {
        let session = self.core.frame_draft_context().map(|context| context.0);
        if self
            .frame_ui
            .controls
            .as_ref()
            .is_some_and(|controls| Some(controls.session) != session)
        {
            self.frame_ui.controls = None;
        }
        if self.core.frame_context().is_none() {
            self.frame_ui.deadline = None;
            return;
        }
        if let Some(deadline) = self.core.resume_frame_position(Instant::now()) {
            self.arm_frame_deadline(Some(deadline), cx);
        }
    }

    pub(super) fn frame_form(
        &mut self,
        palette: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        use crate::{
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
        let Some((session, media, draft)) = self.core.frame_draft_context() else {
            return div();
        };
        let editor = self.core.frame_context().map(|(_, editor)| editor);
        let video = media.and_then(|media| media.video_streams.first());
        if media.is_some() && video.is_none() {
            return components::centered_state(
                components::StateIcon::Unavailable,
                "No video track",
                "Choose a source with a video track to capture a frame.",
                None,
                palette,
            );
        }
        let text = draft.timestamp_text().to_owned();
        let duration = media.and_then(|media| media.duration);
        let value = draft
            .displayed_position()
            .display_timestamp()
            .milliseconds();
        let position = media.and_then(|media| draft.valid_position(media));
        let valid = position.is_some();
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
                        if media.is_some() {
                            "The selected frame is outside the source duration.".to_owned()
                        } else {
                            String::new()
                        }
                    }),
                    Err(error) => error.to_string(),
                },
            )
        }
        .filter(|message| !message.is_empty());
        let (width, height) = (
            video.and_then(|video| video.width).unwrap_or(640).max(1),
            video.and_then(|video| video.height).unwrap_or(360).max(1),
        );
        let enabled = self.can_navigate() && media.is_some();
        let timestamp_enabled =
            self.can_navigate() && (media.is_some() || self.core.source_workspace_is_editable());
        let stepping = editor.is_some_and(|editor| editor.pending_step.is_some());
        let playing = self.core.playback_active();
        let playback_error = editor.and_then(|editor| editor.playback_error.clone());
        let step_error =
            editor.and_then(|editor| editor.step_error.as_ref().map(ToString::to_string));
        const STEPS: [FrameStep; 4] = [
            FrameStep::One,
            FrameStep::Two,
            FrameStep::Five,
            FrameStep::Ten,
        ];
        const STEP_LABELS: [&str; 5] = ["1 frame", "2 frames", "5 frames", "10 frames", "Custom"];
        use components::IconRole;
        let step = draft.step();
        let step_index = STEPS.iter().position(|&choice| choice == step).unwrap_or(4);
        let custom_selected = step_index == 4;
        let custom_text = self
            .frame_ui
            .controls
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
            } else if !editor.is_some_and(|editor| editor.has_source_identity()) {
                Some("Source identity unavailable")
            } else if !amount.is_some_and(|amount| {
                editor
                    .zip(media)
                    .is_some_and(|(editor, media)| editor.can_step(media, direction, amount))
            }) {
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
            .frame_ui
            .controls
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
                        root.frame_ui
                            .controls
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
                            .frame_ui
                            .controls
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
                        || !root
                            .core
                            .frame_draft_context()
                            .is_some_and(|(id, _, draft)| {
                                id == session && matches!(draft.step(), FrameStep::Custom(_))
                            })
                        || root
                            .core
                            .frame_context()
                            .is_some_and(|(_, editor)| editor.pending_step.is_some())
                    {
                        return;
                    }
                    if let Some(controls) = root
                        .frame_ui
                        .controls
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
                        .frame_draft_context()
                        .is_some_and(|context| context.0 == session)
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
                        .frame_draft_context()
                        .is_some_and(|context| context.0 == session)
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
            self.frame_ui.controls = Some(FramePositionControls {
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
            .frame_ui
            .controls
            .as_ref()
            .expect("frame controls initialized");
        controls.input.update(cx, |input, _| {
            input.sync(&text, timestamp_enabled && !playing, palette)
        });
        // The step size is a preference, so it stays editable before metadata and tools.
        let step_enabled = timestamp_enabled
            && !stepping
            && media.is_none_or(|media| !media.video_streams.is_empty());
        controls.step.update(cx, |dropdown, cx| {
            dropdown.sync(step_index, step_enabled, palette, cx)
        });
        controls.custom_step.update(cx, |input, _| {
            input.sync(
                &controls.custom_text,
                step_enabled && custom_selected,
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
        } else if media.is_none() {
            "Play: wait for media inspection"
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
            crate::layout::live_preview_size(preview_width, [width as usize, height as usize]);
        let empty_preview = ::media::frame_capture::preview::FramePreview::default();
        let preview_state = editor.map_or(&empty_preview, |editor| &editor.preview);
        let busy = if media.is_none() && self.core.source_workspace_is_inspecting() && tools_ready {
            Some("Checking file")
        } else if stepping || crate::frame_preview::loading(preview_state) {
            Some(if preview_state.retained_image().is_some() {
                "Updating preview"
            } else {
                "Seeking frame"
            })
        } else if preview_state.retained_image().is_none() && playing {
            Some("Starting playback")
        } else {
            None
        };
        let [minimum_width, minimum_height] = crate::layout::FRAME_PREVIEW_MIN_STAGE_SIZE;
        let preview = self.frame_ui.preview.render(
            preview_state,
            position,
            [
                preview_size[0].max(minimum_width).min(preview_width),
                preview_size[1].max(minimum_height),
            ],
            crate::frame_preview::view::PreviewOverlay {
                dimensions: video.and_then(|video| video.width.zip(video.height)),
                busy,
                empty_message: media.is_none().then_some(
                    if self.core.source_workspace_error().is_some() {
                        "Preview unavailable"
                    } else {
                        "Preview pending inspection"
                    },
                ),
            },
            palette,
        );
        // Equal flexible side columns center transport controls at wide widths. At narrow
        // widths the three groups reflow as separate rows instead of clipping the timestamp.
        let transport_width = preview_width.min(crate::layout::FRAME_TRANSPORT_MAX_WIDTH);
        let timestamp_width = ui_px(crate::layout::FRAME_POSITION_EDITOR_WIDTH).max(
            components::text_width(window.text_system(), TextRole::Control, "00:00:00.000")
                + ui_px(2. * (M.compact + M.rule)),
        );
        let duration_label = duration.map_or_else(
            || {
                if media.is_none() {
                    "Duration pending".to_owned()
                } else {
                    "Duration unknown".to_owned()
                }
            },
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
        let wide = transport_width >= crate::layout::FRAME_TRANSPORT_INLINE_MIN_WIDTH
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
                        .max_w(ui_px(crate::layout::FRAME_TRANSPORT_MAX_WIDTH))
                        .flex()
                        .flex_col()
                        .gap(ui_px(M.compact))
                        .children(media.is_none().then(|| div().h(ui_px(M.compact_height))))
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
        }) && self.frame_ui.controls.as_ref().is_some_and(|controls| {
            controls.session == session
                && (!matches!(expected, FrameStep::Custom(_))
                    || (!controls.custom_step.read(cx).composing()
                        && crate::frame_capture::parse_custom_step(&controls.custom_text)
                            == Some(expected)))
        })
    }

    pub(super) fn frame_position_committed(&self, session: u64, cx: &App) -> bool {
        self.frame_ui.controls.as_ref().is_some_and(|controls| {
            controls.session == session && !controls.input.read(cx).composing()
        })
    }

    pub(super) fn frame_fields_ready(&self, session: u64, cx: &App) -> bool {
        self.frame_position_committed(session, cx)
            && self.core.frame_context().is_some_and(|(media, editor)| {
                // Start pauses playback itself and captures the displayed frame.
                editor.session_id == session
                    && editor.pending_step.is_none()
                    && editor.selection.can_capture(media)
            })
    }

    pub(super) fn settle_frame_work(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.resume_frame_position(cx);
        let wake = self.lifecycle.wake.clone();
        let frame_changed = self
            .core
            .poll_frame_position(Instant::now(), move || background::notify(&wake));
        let wake = self.lifecycle.wake.clone();
        let copy_changed = self.core.poll_frame_copy(
            WindowOwner::from_window(window)
                .ok()
                .map(WindowOwner::native_handle),
            move || background::notify(&wake),
        );
        frame_changed || copy_changed
    }

    pub(super) fn frame_copy_button(
        &self,
        session: u64,
        palette: Palette,
        window: &Window,
        cx: &Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        use app_core::app::frame_capture::FrameCopyStatus;
        let status = self
            .core
            .frame_context()
            .map(|(_, editor)| editor.copy_status)
            .unwrap_or_default();
        let label = match status {
            FrameCopyStatus::Copied => "Copied",
            FrameCopyStatus::Failed => "Retry copy",
            FrameCopyStatus::Copying | FrameCopyStatus::Idle => "Copy frame",
        };
        let mut copy = Button::new("copy-frame", label, Tone::Standard);
        copy.alternate_labels = &["Copy frame", "Copied", "Retry copy"];
        let disabled_reason = if self.core.copy_active() {
            Some("Copying frame")
        } else if self.core.playback_active() {
            Some("Pause playback to copy")
        } else if self.core.admission_active() || self.core.queue().scheduler().is_started() {
            Some("Wait for processing to finish")
        } else if self.core.source_workspace_is_inspecting() {
            Some("Wait for inspection")
        } else if !self.frame_position_committed(session, cx)
            || !self.core.frame_copy_allowed(session)
        {
            Some("Select a valid frame")
        } else {
            None
        };
        if disabled_reason.is_none() && self.can_navigate() {
            copy.state = ActionState::Enabled(self.shortcut_click(
                Command::CopyFrame,
                cx,
                move |root, _, cx| {
                    if root.can_navigate() && root.frame_position_committed(session, cx) {
                        let wake = root.lifecycle.wake.clone();
                        root.core.start_frame_copy(
                            session,
                            ::media::media::process::MediaProcessWake::new(move |_| {
                                background::notify(&wake)
                            }),
                        );
                        cx.notify();
                    }
                },
            ));
        }
        copy.render_leading_icon(components::IconRole::Copy, palette, window)
            .aria_label(if status == FrameCopyStatus::Failed {
                "Retry copy"
            } else {
                "Copy frame"
            })
            .when_some(disabled_reason, |button, reason| {
                button.aria_description(reason)
            })
            .when(
                status == FrameCopyStatus::Copied && disabled_reason.is_none(),
                |button| button.aria_description("Copied"),
            )
    }
}

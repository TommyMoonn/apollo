//! Settings-only keyboard capture and explicit conflict resolution.
use gpui::{Context, Div, KeyDownEvent, Pixels, Window, div, prelude::*, rgba};

use crate::settings::shortcuts::{AssignmentError, Command, ShortcutPreferences};
use crate::ui::{
    components::{self, ActionState, Button, Tone},
    design::{METRICS as M, Palette, TextRole, ui_px},
};

use super::{
    ApolloRoot,
    settings_view::{preference_row, section},
};

pub(super) enum ShortcutEdit {
    Capture {
        command: Command,
        invalid: bool,
    },
    Conflict {
        command: Command,
        binding: String,
        conflicts: Vec<Command>,
    },
}

impl ShortcutEdit {
    fn command(&self) -> Command {
        match self {
            Self::Capture { command, .. } | Self::Conflict { command, .. } => *command,
        }
    }
}

fn command_label(command: Command) -> &'static str {
    match command {
        Command::OpenFiles => "Open files",
        Command::Settings => "Open / close Settings",
        Command::OpenQueue => "Open Queue",
        Command::Back => "Back",
        Command::AudioMix => "Audio Mix",
        Command::Upscale => "Upscale",
        Command::Remux => "Remux",
        Command::AudioExtract => "Audio Extract",
        Command::FrameCapture => "Frame Capture",
        Command::ProcessNow => "Process now",
        Command::AddToQueue => "Add to queue",
        Command::StartQueue => "Start queue",
        Command::StopAfterCurrent => "Stop after current",
        Command::PreviousFrame => "Previous frame",
        Command::NextFrame => "Next frame",
        Command::PreviousFrames => "Jump backward",
        Command::NextFrames => "Jump forward",
        Command::PlayPause => "Play / pause",
        Command::CopyFrame => "Copy frame",
    }
}

fn group(command: Command) -> &'static str {
    match command {
        Command::OpenFiles | Command::Settings | Command::OpenQueue | Command::Back => {
            "Application"
        }
        Command::AudioMix
        | Command::Upscale
        | Command::Remux
        | Command::AudioExtract
        | Command::FrameCapture
        | Command::ProcessNow
        | Command::AddToQueue => "Operations",
        Command::StartQueue | Command::StopAfterCurrent => "Queue",
        Command::PreviousFrame
        | Command::NextFrame
        | Command::PreviousFrames
        | Command::NextFrames
        | Command::PlayPause
        | Command::CopyFrame => "Frame Capture",
    }
}

fn binding_label(binding: Option<&str>) -> String {
    binding.map_or_else(
        || "Unbound".into(),
        |value| {
            value
                .split('+')
                .map(|part| match part {
                    "ctrl" => "Ctrl".into(),
                    "shift" => "Shift".into(),
                    "escape" => "Esc".into(),
                    _ => part.to_ascii_uppercase(),
                })
                .collect::<Vec<String>>()
                .join("+")
        },
    )
}

impl ApolloRoot {
    pub(super) fn shortcuts_surface(
        &self,
        palette: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let prefs = &self.core.settings.shortcuts;
        let enabled = self.can_navigate();
        let mut reset = Button::new("reset-shortcuts", "Reset shortcuts", Tone::Standard);
        if enabled && !prefs.is_default() {
            reset.state = ActionState::Enabled(Box::new(cx.listener(|root, _, window, cx| {
                if root.can_navigate() {
                    let before = root.core.settings.clone();
                    root.core.settings.shortcuts = ShortcutPreferences::default();
                    root.persist_changed_settings(&before);
                    window.focus(&root.shortcut_focus[&Command::OpenFiles], cx);
                    cx.notify();
                }
            })));
        }
        let binding_width =
            Button::new("shortcut-width", "Ctrl+Shift+W", Tone::Standard).measured_width(window);
        div()
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .gap(ui_px(M.section))
            .child(
                TextRole::Secondary
                    .apply(div())
                    .text_color(rgba(palette.secondary()))
                    .child("Select a binding to record a shortcut. Esc is reserved for Back."),
            )
            .children(
                ["Application", "Operations", "Queue", "Frame Capture"].map(|name| {
                    section(name).children(
                        Command::ALL
                            .into_iter()
                            .filter(|command| group(*command) == name)
                            .map(|command| {
                                self.shortcut_row(command, binding_width, palette, window, cx)
                            }),
                    )
                }),
            )
            .child(
                div().flex().justify_end().child(
                    reset
                        .render(palette, window)
                        .when(enabled && !prefs.is_default(), |button| {
                            button.track_focus(&self.shortcut_reset_focus)
                        }),
                ),
            )
    }

    fn shortcut_row(
        &self,
        command: Command,
        binding_width: Pixels,
        palette: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let prefs = &self.core.settings.shortcuts;
        let enabled = self.can_navigate() && command != Command::Back;
        let label = binding_label(prefs.binding(command));
        let mut bind = Button::new(("shortcut-bind", command as u64), &label, Tone::Standard);
        let mut reset = Button::new(("shortcut-reset", command as u64), "Reset", Tone::Quiet);
        if enabled {
            bind.state = ActionState::Enabled(Box::new(cx.listener(move |root, _, window, cx| {
                if root.can_navigate() {
                    root.shortcut_edit = Some(ShortcutEdit::Capture {
                        command,
                        invalid: false,
                    });
                    root.confirmation_modal.focus_cancel(window, cx);
                    cx.notify();
                }
            })));
            if prefs.binding(command) != command.default_binding() {
                reset.state =
                    ActionState::Enabled(Box::new(cx.listener(move |root, _, window, cx| {
                        if root.can_navigate() {
                            root.apply_shortcut_edit(
                                command,
                                command.default_binding().map(str::to_owned),
                                &[],
                                window,
                                cx,
                            );
                        }
                    })));
            }
        }
        let controls = div()
            .flex()
            .items_center()
            .gap(ui_px(M.tight))
            .child(
                bind.render(palette, window)
                    .w(binding_width)
                    .aria_label(format!("{}: {label}", command_label(command)))
                    .when(enabled, |button| {
                        button.track_focus(&self.shortcut_focus[&command])
                    }),
            )
            .child(
                reset
                    .render(palette, window)
                    .aria_label(format!("Reset {} shortcut", command_label(command))),
            );
        preference_row(command_label(command), None, controls, palette)
    }

    fn apply_shortcut_edit(
        &mut self,
        command: Command,
        binding: Option<String>,
        confirmed: &[Command],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let before = self.core.settings.clone();
        match self
            .core
            .settings
            .shortcuts
            .assign(command, binding.clone(), confirmed)
        {
            Ok(()) => {
                self.persist_changed_settings(&before);
                self.shortcut_edit = None;
                window.focus(&self.shortcut_focus[&command], cx);
            }
            Err(AssignmentError::Conflict(conflicts)) => {
                if let Some(binding) = binding {
                    self.shortcut_edit = Some(ShortcutEdit::Conflict {
                        command,
                        binding,
                        conflicts,
                    });
                    self.confirmation_modal.focus_cancel(window, cx);
                }
            }
            Err(AssignmentError::Invalid) => {
                self.shortcut_edit = Some(ShortcutEdit::Capture {
                    command,
                    invalid: true,
                });
            }
        }
        cx.notify();
    }

    pub(super) fn dismiss_shortcut_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(edit) = self.shortcut_edit.take() {
            window.focus(&self.shortcut_focus[&edit.command()], cx);
            cx.notify();
        }
    }

    pub(super) fn handle_shortcut_edit_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let stroke = &event.keystroke;
        let modifiers = stroke.modifiers;
        if stroke.key == "escape" && !modifiers.modified() {
            if !event.is_held {
                self.dismiss_shortcut_edit(window, cx);
            }
        } else if stroke.key == "tab" && !modifiers.control && !modifiers.alt && !modifiers.platform
        {
            self.confirmation_modal.cycle_focus(window, cx);
        } else if !event.is_held
            && let Some(ShortcutEdit::Capture { command, .. }) = self.shortcut_edit.as_ref()
        {
            let command = *command;
            if let Some(chord) = crate::ui::shortcuts::chord(event) {
                self.apply_shortcut_edit(command, Some(chord), &[], window, cx);
            } else if !event.prefer_character_input
                && !matches!(
                    stroke.key.as_str(),
                    "control" | "ctrl" | "shift" | "alt" | "meta" | "enter" | "space"
                )
            {
                self.shortcut_edit = Some(ShortcutEdit::Capture {
                    command,
                    invalid: true,
                });
                cx.notify();
            }
        }
        // Capture and conflict dialogs never dispatch an application shortcut.
        cx.stop_propagation();
    }

    pub(super) fn shortcut_edit_view(
        &self,
        palette: Palette,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<gpui::Deferred> {
        let edit = self.shortcut_edit.as_ref()?;
        let command = edit.command();
        let mut cancel = Button::new("shortcut-cancel", "Cancel", Tone::Standard);
        cancel.state = ActionState::Enabled(Box::new(
            cx.listener(|root, _, window, cx| root.dismiss_shortcut_edit(window, cx)),
        ));
        let title = format!("Shortcut: {}", command_label(command));
        let (message, confirm) = match edit {
            ShortcutEdit::Capture { invalid, .. } => {
                let message = if *invalid {
                    "Unsupported shortcut. Use Ctrl+letter, Ctrl+digit, Ctrl+comma or Ctrl+Shift+letter. Editing shortcuts are reserved."
                } else {
                    "Press a Ctrl shortcut. Esc cancels; Clear removes the binding."
                };
                let mut clear = Button::new("shortcut-clear", "Clear", Tone::Standard);
                clear.state = ActionState::Enabled(Box::new(cx.listener(move |root, _, window, cx| {
                    if matches!(root.shortcut_edit, Some(ShortcutEdit::Capture { command: active, .. }) if active == command) {
                        root.apply_shortcut_edit(command, None, &[], window, cx);
                    }
                })));
                (message.to_owned(), clear)
            }
            ShortcutEdit::Conflict {
                binding, conflicts, ..
            } => {
                let message = format!(
                    "{} is already assigned to {} in overlapping contexts. Reassign it to {} and clear those bindings?",
                    binding_label(Some(binding)),
                    conflicts
                        .iter()
                        .map(|command| command_label(*command))
                        .collect::<Vec<_>>()
                        .join(", "),
                    command_label(command)
                );
                let mut confirm = Button::new("shortcut-reassign", "Reassign", Tone::Primary);
                confirm.state =
                    ActionState::Enabled(Box::new(cx.listener(|root, _, window, cx| {
                        if let Some(ShortcutEdit::Conflict {
                            command,
                            binding,
                            conflicts,
                        }) = &root.shortcut_edit
                        {
                            let (command, binding, conflicts) =
                                (*command, binding.clone(), conflicts.clone());
                            root.apply_shortcut_edit(
                                command,
                                Some(binding),
                                &conflicts,
                                window,
                                cx,
                            );
                        }
                    })));
                (message, confirm)
            }
        };
        Some(
            self.confirmation_modal
                .render(&title, &message, cancel, confirm, palette, window),
        )
    }
}

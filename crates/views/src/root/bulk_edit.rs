//! Queue bulk settings composition, confirmation and session-scoped presentation.

use super::{ApolloRoot, operation_form::FRAME_FORMATS};
use crate::shell;
use ::media::media::container::MediaContainer;
use ::ui::{
    components::{self, ActionState, Button, Tone},
    design::{METRICS as M, Palette, TextRole, ui_px},
};
use app_core::app::Operation;
use gpui::{App, Context, Window, div, prelude::*};

#[derive(Clone, Copy, PartialEq, Eq)]
enum BulkEditConfirmation {
    Discard,
    ReplaceOverrides,
}

struct SharedTimestampControl {
    session: u64,
    input: gpui::Entity<::ui::text_input::TextInput>,
    _subscription: gpui::Subscription,
    _observation: gpui::Subscription,
}

#[derive(Default)]
pub(super) struct BulkEditPresentation {
    confirmation: Option<BulkEditConfirmation>,
    timestamp: Option<SharedTimestampControl>,
}

impl BulkEditPresentation {
    pub(super) fn has_confirmation(&self) -> bool {
        self.confirmation.is_some()
    }
}

impl ApolloRoot {
    pub(super) fn retire_bulk_edit_controls(&mut self) {
        if self.bulk_ui.timestamp.as_ref().is_some_and(|field| {
            self.core
                .shared_defaults_editor()
                .is_none_or(|edit| edit.session_id != field.session)
        }) {
            self.bulk_ui.timestamp = None;
        }
    }

    pub(super) fn render_bulk_edit(
        &mut self,
        back: Button<'_>,
        palette: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (gpui::Div, gpui::Div, gpui::Div) {
        let summary = self.core.queue_bulk_edit_summary();
        let header = shell::header(
            shell::header_row(
                Some(back.render_icon(components::IconRole::Back, palette, window)),
                "Edit all",
                TextRole::PageTitle,
                summary.map(|summary| {
                    format!(
                        "{} compatible files · {}",
                        summary.total,
                        summary.operation.label()
                    )
                }),
                None,
                div(),
                palette,
            ),
            summary.map(|summary| div().child(components::heading(summary.operation.label()))),
            palette,
        );
        let (body, actions) = self.shared_defaults_form(palette, window, cx);
        (header, body, actions)
    }

    pub(super) fn finish_bulk_edit(
        &mut self,
        apply: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_navigate() {
            return;
        }
        let Some(summary) = self.core.queue_bulk_edit_summary() else {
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
            self.restore_bulk_focus(summary.operation, window, cx);
        }
        cx.notify();
    }

    fn restore_bulk_focus(
        &mut self,
        operation: Operation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.invalidate_drag();
        self.resume_frame_position(cx);
        let focus = self.queue_ui.bulk_focus(operation);
        window.focus(focus, cx);
    }

    fn request_bulk_edit_confirmation(
        &mut self,
        confirmation: BulkEditConfirmation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.bulk_ui.confirmation.is_some() {
            return;
        }
        self.invalidate_drag();
        self.previous_focus = window.focused(cx);
        self.bulk_ui.confirmation = Some(confirmation);
        self.confirmation_modal.focus_cancel(window, cx);
        cx.notify();
    }

    pub(super) fn resolve_bulk_edit_confirmation(
        &mut self,
        confirmed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(confirmation) = self.bulk_ui.confirmation.take() else {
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
                .map(|operation| self.queue_ui.bulk_focus(operation).clone())
                .unwrap_or_else(|| self.queue_ui.back_focus().clone())
        } else {
            previous.unwrap_or_else(|| self.focus.clone())
        };
        window.focus(&focus, cx);
        cx.notify();
    }

    pub(super) fn bulk_edit_confirmation_view(
        &self,
        palette: Palette,
        window: &Window,
        cx: &Context<Self>,
    ) -> gpui::Deferred {
        let confirmation = self
            .bulk_ui
            .confirmation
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
        if !self.core.shared_defaults_valid(session) {
            return false;
        }
        match edit.active_operation {
            Operation::VideoUpscale => self.upscale_fields_valid(session, cx),
            Operation::FrameCapture => {
                self.bulk_ui.timestamp.as_ref().is_some_and(|field| {
                    field.session == session && !field.input.read(cx).composing()
                })
            }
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
        use ::ui::text_input::{Changed, TextInput};
        let (Some(edit), Some(summary)) = (
            self.core.shared_defaults_editor(),
            self.core.queue_bulk_edit_summary(),
        ) else {
            return (div(), div());
        };
        let session = edit.session_id;
        let operation = edit.active_operation;
        let enabled = self.can_navigate();
        let format_index = match operation {
            Operation::AudioMix => usize::from(
                edit.audio_mix.container() == ::media::audio_mix::model::OutputContainer::Mkv,
            ),
            Operation::Remux => usize::from(edit.remux.container() == MediaContainer::Matroska),
            Operation::AudioExtract => crate::audio_extract::FORMATS
                .iter()
                .position(|format| *format == edit.audio_extract.format())
                .expect("supported format"),
            Operation::FrameCapture => {
                usize::from(edit.frame_capture.selection.format() == FRAME_FORMATS[1])
            }
            Operation::VideoUpscale => 0,
        };
        let timestamp = edit.frame_capture.selection.timestamp_text().to_owned();
        let mut body = div().flex().flex_col().gap(ui_px(M.related)).w_full();
        let mut ready = true;
        let apply_count = if summary.replace_overrides {
            summary.total
        } else {
            summary.total.saturating_sub(summary.overridden)
        };
        let scope = if summary.overridden > 0 && !summary.replace_overrides {
            format!(
                "{apply_count} of {} compatible files · {} custom settings preserved · {} moved to Next start · New imports excluded",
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
            if apply_count == 0 {
                body = body.child(components::inline_message(
                    "All selected files have custom settings. Turn off Preserve custom settings to replace them.",
                    palette,
                ));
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
                    .bulk_ui
                    .timestamp
                    .as_ref()
                    .is_none_or(|field| field.session != session)
                {
                    let input = cx.new(|cx| {
                        TextInput::new_labeled(timestamp.clone(), "Timestamp (HH:MM:SS.mmm)", cx)
                    });
                    let subscription =
                        cx.subscribe(&input, move |root, _, change: &Changed, cx| {
                            if root.can_navigate()
                                && root
                                    .core
                                    .set_shared_frame_timestamp(session, change.0.clone())
                            {
                                cx.notify();
                            }
                        });
                    let observation = cx.observe(&input, |_, _, cx| cx.notify());
                    self.bulk_ui.timestamp = Some(SharedTimestampControl {
                        session,
                        input,
                        _subscription: subscription,
                        _observation: observation,
                    });
                }
                let field = self.bulk_ui.timestamp.as_ref().expect("timestamp control");
                field
                    .input
                    .update(cx, |input, _| input.sync(&timestamp, enabled, palette));
                let feedback =
                    match timestamp.parse::<::media::frame_capture::model::FrameTimestamp>() {
                        Ok(value) => ::media::frame_capture::validation::validate_frame_timestamp(
                            value, None,
                        )
                        .err()
                        .map(|error| error.to_string()),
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
        let mut cancel = Button::new("cancel-batch-defaults", "Cancel", Tone::Standard);
        let apply_label = format!("Apply to {apply_count} files");
        let mut apply = Button::new("apply-batch-defaults", &apply_label, Tone::Primary);
        if enabled {
            cancel.state = ActionState::Enabled(Box::new(
                cx.listener(|root, _, window, cx| root.finish_bulk_edit(false, window, cx)),
            ));
            if ready && apply_count > 0 && self.shared_defaults_ready(session, cx) {
                apply.state =
                    ActionState::Enabled(Box::new(cx.listener(move |root, _, window, cx| {
                        if root.shared_defaults_ready(session, cx) {
                            root.finish_bulk_edit(true, window, cx);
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
}

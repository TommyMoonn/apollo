//! Batch workspace presentation, derived from the retained batch owner.

#[cfg(any(windows, test))]
use crate::app::batch::{BatchItem, BatchReadiness, BatchSetupState, BatchSourceState};

#[cfg(any(windows, test))]
fn status(item: &BatchItem) -> &'static str {
    if matches!(item.source, BatchSourceState::Failed) {
        "Couldn't open"
    } else if !item.included {
        "Skipped"
    } else {
        match item.readiness {
            BatchReadiness::Inspecting => "Checking",
            BatchReadiness::Ready => "Ready",
            BatchReadiness::NeedsAttention => "Needs review",
            BatchReadiness::Incompatible => "Incompatible",
        }
    }
}

#[cfg(any(windows, test))]
fn counts(batch: &BatchSetupState) -> (usize, usize) {
    let included = batch.items.iter().filter(|item| item.included);
    (
        included.clone().count(),
        included
            .filter(|item| item.readiness == BatchReadiness::Ready)
            .count(),
    )
}

#[cfg(windows)]
mod view {
    use super::{counts, status};
    use crate::{
        app::batch::{BatchItemId, BatchReadiness, BatchSetupState},
        queue::QueuedOperation,
        ui::{
            components::{self, ActionState, Button, Tone},
            design::{METRICS as M, Palette, TextRole, ui_px},
        },
    };
    use gpui::{Div, FocusHandle, Pixels, Role, Window, div, prelude::*, px, rgba, svg};
    use std::path::Path;

    const EDIT: &str = "Edit settings";
    const IDENTITY_MIN_WIDTH: f32 = 180.;
    const REASON_ICON_SIZE: f32 = 16.;
    const TOGGLES: &[&str] = &["Skip", "Include"];
    const STATUSES: &[&str] = &[
        "Checking",
        "Ready",
        "Needs review",
        "Incompatible",
        "Skipped",
        "Couldn't open",
    ];

    #[derive(Clone, Copy)]
    pub(crate) struct BodyState {
        pub animate: bool,
        pub interactive: bool,
    }

    #[derive(Clone, Copy)]
    struct Columns {
        status: Pixels,
        edit: Pixels,
        toggle: Pixels,
        stacked: bool,
    }

    impl Columns {
        fn new(window: &Window) -> Self {
            let status = STATUSES
                .iter()
                .map(|label| {
                    let text =
                        components::text_width(window.text_system(), TextRole::Status, label);
                    if *label == "Checking" {
                        text + ui_px(M.spinner_size + M.compact)
                    } else {
                        text + ui_px(M.tight + REASON_ICON_SIZE)
                    }
                })
                .fold(ui_px(0.), |a, b| a.max(b));
            let edit = Button::new("measure-edit", EDIT, Tone::Standard).measured_width(window);
            let mut toggle = Button::new("measure-toggle", TOGGLES[0], Tone::Standard);
            toggle.alternate_labels = TOGGLES;
            let toggle = toggle.measured_width(window);
            let content_width = window.viewport_size().width - ui_px(2. * (M.inset + M.rule));
            let stacked = content_width
                < status
                    + edit
                    + toggle
                    + ui_px(IDENTITY_MIN_WIDTH + 2. * M.related + M.action_gap);
            Self {
                status,
                edit,
                toggle,
                stacked,
            }
        }

        fn actions(self) -> Pixels {
            self.edit + self.toggle + ui_px(M.action_gap)
        }
    }

    fn name(path: &Path) -> String {
        path.file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
            .into_owned()
    }

    fn columns(row: Div, identity: Div, status: Div, actions: Div, plan: Columns) -> Div {
        row.flex()
            .w_full()
            .min_w_0()
            .gap(ui_px(M.related))
            .when(plan.stacked, |row| {
                row.flex_col().items_start().gap(ui_px(M.compact))
            })
            .when(!plan.stacked, |row| row.items_center())
            .child(
                identity
                    .when(plan.stacked, |cell| cell.w_full())
                    .when(!plan.stacked, |cell| cell.flex_1()),
            )
            .child(
                status
                    .flex()
                    .items_center()
                    .min_h(ui_px(M.compact_height))
                    .w(plan.status)
                    .flex_shrink_0(),
            )
            .child(
                actions
                    .w(plan.actions())
                    .max_w_full()
                    .flex_shrink_0()
                    .when(plan.stacked, |cell| cell.ml_auto()),
            )
    }

    fn column_guide(plan: Columns, palette: Palette) -> Div {
        let label = |text: &'static str| {
            TextRole::Secondary
                .apply(div())
                .text_color(rgba(palette.secondary()))
                .child(text)
        };
        columns(
            div(),
            label("File"),
            label("Status"),
            label("Actions").text_right(),
            plan,
        )
    }

    pub(crate) fn body(
        batch: &BatchSetupState,
        state: BodyState,
        palette: Palette,
        window: &Window,
        mut edit_state: impl FnMut(BatchItemId) -> (ActionState, Option<FocusHandle>),
        mut toggle_state: impl FnMut(BatchItemId) -> ActionState,
    ) -> Div {
        if batch.items.is_empty() {
            return components::centered_state(
                components::StateIcon::Unavailable,
                "No files",
                "Add files to configure a batch.",
                None,
                palette,
            );
        }
        let plan = Columns::new(window);
        let show_custom = batch.items.iter().any(|item| item.overridden);
        let mut content = div()
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .gap(ui_px(M.compact));
        if !plan.stacked {
            content = content.child(column_guide(plan, palette));
        }
        for (index, item) in batch.items.iter().enumerate() {
            let id = item.id;
            let source = item.path.to_string_lossy().into_owned();
            let output = item.operation.as_ref().map(QueuedOperation::output);
            let description = match output {
                Some(path) => format!("Source: {source}. Destination: {}", path.display()),
                None => format!("Source: {source}. Destination not yet available."),
            };
            let mut identity = div()
                .flex()
                .flex_col()
                .min_w_0()
                .gap(ui_px(M.tight))
                .child(components::with_tooltip(
                    TextRole::Body
                        .apply(div())
                        .id("source-name")
                        .truncate()
                        .child(name(&item.path)),
                    source.clone(),
                    palette,
                ))
                .child(components::with_tooltip(
                    TextRole::Secondary
                        .apply(div())
                        .id("output-name")
                        .text_color(rgba(palette.secondary()))
                        .truncate()
                        .child(output.map_or_else(
                            || "No destination".to_owned(),
                            |path| format!("→ {}", name(path)),
                        )),
                    output.map_or_else(
                        || "Destination not yet available".to_owned(),
                        |path| path.to_string_lossy().into_owned(),
                    ),
                    palette,
                ));
            if show_custom {
                identity = identity.child(
                    TextRole::Secondary
                        .apply(div())
                        .text_color(rgba(palette.secondary()))
                        .min_h(px(TextRole::Secondary.resolve().line_height))
                        .children(item.overridden.then_some("Custom settings")),
                );
            }
            let reason = item
                .reason
                .as_deref()
                .filter(|reason| !reason.trim().is_empty());
            let description = match reason {
                Some(reason) => format!("{description} {reason}"),
                None => description,
            };
            let status = if item.readiness == BatchReadiness::Inspecting {
                div().child(
                    components::spinner("inspection", "Checking", palette, state.animate)
                        .justify_start(),
                )
            } else {
                let icon = reason.map(|_| {
                    div()
                        .id("review-reason-icon")
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(ui_px(REASON_ICON_SIZE))
                        .flex_shrink_0()
                        .child(
                            svg()
                                .path("icons/alert-circle.svg")
                                .size(ui_px(REASON_ICON_SIZE))
                                .text_color(rgba(palette.foreground)),
                        )
                });
                let group =
                    components::status(None, status(item), palette, icon).gap(ui_px(M.tight));
                match reason {
                    Some(reason) => div().child(components::with_tooltip(
                        group.id("review-reason"),
                        reason,
                        palette,
                    )),
                    None => group,
                }
            };
            let mut actions = div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_end()
                .gap(ui_px(M.action_gap));
            let mut edit = Button::new("edit-settings", EDIT, Tone::Standard);
            let focus = if state.interactive && item.can_edit() {
                let (action, focus) = edit_state(id);
                edit.state = action;
                focus
            } else {
                None
            };
            let edit = edit
                .render(palette, window)
                .w(plan.edit)
                .aria_label(format!("Edit settings for {}", name(&item.path)));
            let edit = if let Some(focus) = focus {
                edit.track_focus(&focus)
            } else {
                edit
            };
            if item.can_edit() {
                actions = actions.child(edit);
            } else {
                // Disabled actions have a reason without adding a tab stop.
                actions = actions.child(components::with_tooltip(
                    div().id("edit-unavailable").child(edit),
                    reason.unwrap_or("Wait for file inspection to finish."),
                    palette,
                ));
            }
            if item.can_toggle_included() {
                let mut button = Button::new(
                    "toggle-inclusion",
                    if item.included { "Skip" } else { "Include" },
                    Tone::Standard,
                );
                button.alternate_labels = TOGGLES;
                if state.interactive {
                    button.state = toggle_state(id);
                }
                actions = actions.child(button.render(palette, window).w(plan.toggle).aria_label(
                    format!(
                        "{} {}",
                        if item.included { "Skip" } else { "Include" },
                        name(&item.path)
                    ),
                ));
            } else {
                actions = actions.child(div().w(plan.toggle).flex_shrink_0());
            }
            content = content
                .when(index > 0, |content| {
                    content.child(components::separator(palette))
                })
                .child(
                    div()
                        .id(("batch-item", id.0))
                        .role(Role::Group)
                        .aria_label(format!("{}, {}", name(&item.path), super::status(item)))
                        .aria_description(description)
                        .flex()
                        .flex_col()
                        .gap(ui_px(M.compact))
                        .child(columns(
                            div().min_h(
                                px(TextRole::Body.resolve().line_height
                                    + TextRole::Secondary.resolve().line_height)
                                    + ui_px(M.tight),
                            ),
                            identity,
                            status,
                            actions.min_h(ui_px(M.compact_height)),
                            plan,
                        )),
                );
        }
        if batch.has_repeated_sources() {
            content = content.child(components::inline_message("Repeated sources are kept as separate items. Included destinations must be different.", palette));
        }
        if let Some(error) = &batch.error {
            content = content.child(components::inline_message(error.clone(), palette));
        }
        if let Some(error) = &batch.append_error {
            let message = [Some(error.message()), error.guidance(), error.diagnostic()]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join("\n");
            content = content.child(components::inline_message(message, palette));
        }
        content
    }

    pub(crate) fn footer(
        batch: &BatchSetupState,
        enqueue_state: ActionState,
        palette: Palette,
        window: &Window,
    ) -> Div {
        let (included, ready) = counts(batch);
        let label = format!(
            "Add {included} {} to queue",
            if included == 1 { "job" } else { "jobs" }
        );
        let summary = format!(
            "{included} of {} included · {ready} ready",
            batch.items.len()
        );
        let block_reason = batch.enqueue_block_reason();
        let mut enqueue = Button::new("batch-enqueue", &label, Tone::Primary);
        enqueue.state = enqueue_state;
        let enqueue = enqueue
            .render(palette, window)
            .aria_description(block_reason.unwrap_or("Add all included jobs to the queue."));
        // Keep the footer geometry constant while preserving the reason the action is disabled.
        // The tooltip overlays the button and never participates in layout.
        let enqueue = if let Some(reason) = block_reason {
            components::with_tooltip(enqueue, reason, palette)
        } else {
            enqueue
        };
        div()
            .flex()
            .flex_col()
            .gap(ui_px(M.action_inset))
            .child(components::separator(palette))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(ui_px(M.action_gap))
                    .child(
                        TextRole::Secondary
                            .apply(div())
                            .text_color(rgba(palette.secondary()))
                            .flex_1()
                            .min_w_0()
                            .child(summary),
                    )
                    .child(enqueue),
            )
    }
}

#[cfg(windows)]
pub(crate) use view::{BodyState, body, footer};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{BatchOrigin, Operation, batch::BatchItemId};

    fn item(
        id: usize,
        readiness: BatchReadiness,
        included: bool,
        source: BatchSourceState,
    ) -> BatchItem {
        BatchItem {
            id: BatchItemId(id),
            path: format!("file-{id}.mkv").into(),
            included,
            source,
            operation: None,
            readiness,
            reason: None,
            overridden: false,
        }
    }

    #[test]
    fn failed_inspection_is_distinct_from_user_exclusion_and_counts_exclude_skipped() {
        let failed = item(
            0,
            BatchReadiness::Incompatible,
            false,
            BatchSourceState::Failed,
        );
        let checking = item(
            1,
            BatchReadiness::Inspecting,
            true,
            BatchSourceState::Inspecting,
        );
        let mut skipped = item(
            2,
            BatchReadiness::Ready,
            false,
            BatchSourceState::Inspecting,
        );
        assert_eq!(status(&failed), "Couldn't open");
        assert_eq!(status(&checking), "Checking");
        assert_eq!(status(&skipped), "Skipped");
        skipped.included = true;
        assert_eq!(status(&skipped), "Ready");
        let batch = BatchSetupState {
            origin: BatchOrigin::NoSource,
            operation: Operation::Remux,
            defaults: None,
            items: vec![failed, checking, skipped],
            error: None,
            append_error: None,
        };
        assert_eq!(counts(&batch), (2, 1));
    }
}

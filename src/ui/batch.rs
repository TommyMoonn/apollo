//! Batch workspace presentation, derived from the retained batch owner.

#[cfg(any(windows, test))]
use crate::app::batch::{BatchItem, BatchReadiness, BatchSourceState};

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
            BatchReadiness::NeedsAttention => "Not ready",
            BatchReadiness::Incompatible => "Incompatible",
        }
    }
}

#[cfg(windows)]
mod view {
    use super::status;
    use crate::{
        app::batch::{BatchItemId, BatchReadiness, BatchSetupState},
        queue::QueuedOperation,
        ui::{
            components::{self, ActionIcon, ActionState, Button, Tone},
            design::{METRICS as M, Palette, TextRole, density_metrics, ui_px},
        },
    };
    use gpui::{Div, FocusHandle, Pixels, Role, Stateful, Window, div, prelude::*, px, rgba};
    use std::path::Path;

    const EDIT: &str = "Edit settings";
    const IDENTITY_MIN_WIDTH: f32 = 180.;
    const TOGGLES: &[&str] = &["Skip", "Include"];
    const STATUSES: &[&str] = &[
        "Checking",
        "Ready",
        "Not ready",
        "Incompatible",
        "Skipped",
        "Couldn't open",
    ];

    #[derive(Clone, Copy)]
    struct Columns {
        status: Pixels,
        edit: Pixels,
        toggle: Pixels,
        stacked: bool,
    }

    impl Columns {
        fn new(window: &Window) -> Self {
            let minimum_status = STATUSES
                .iter()
                .map(|label| {
                    let text =
                        components::text_width(window.text_system(), TextRole::Status, label);
                    if *label == "Checking" {
                        text + ui_px(M.spinner_size + M.compact)
                    } else {
                        text + ui_px(M.tight) + components::warning_slot_size(window)
                    }
                })
                .fold(ui_px(0.), |a, b| a.max(b));
            let edit = Button::new("measure-edit", EDIT, Tone::Standard)
                .measured_width_with(window.text_system(), Some(ActionIcon::Pencil));
            let mut toggle = Button::new("measure-toggle", TOGGLES[0], Tone::Standard);
            toggle.alternate_labels = TOGGLES;
            let toggle = toggle.measured_width(window);
            let content_width = window.viewport_size().width - ui_px(2. * (M.inset + M.rule));
            let status_space = content_width
                - edit
                - toggle
                - ui_px(IDENTITY_MIN_WIDTH + 2. * M.related + M.action_gap);
            let stacked = status_space < minimum_status;
            // Give status its own share of the row rather than letting the file
            // column consume all spare space. Preserve the minimum file width.
            let status = minimum_status.max((content_width * 0.24).min(status_space));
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
        interactive: bool,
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
            .gap(ui_px(density_metrics().row_gap));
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
                .gap(ui_px(density_metrics().detail_gap))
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
                div().child(components::spinner("inspection", "Checking", palette).justify_start())
            } else {
                let icon = reason.map(|_| {
                    components::warning_indicator(TextRole::Status, palette, window)
                        .id("review-reason-icon")
                });
                let group = components::status(None, status(item), palette, window, icon)
                    .gap(ui_px(M.tight));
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
            let focus = if interactive && item.can_edit() {
                let (action, focus) = edit_state(id);
                edit.state = action;
                focus
            } else {
                None
            };
            let edit = edit
                .render_leading_icon(ActionIcon::Pencil, palette, window)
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
                if interactive {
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
                        .py(ui_px(density_metrics().extra_row_padding))
                        .child(columns(
                            div().min_h(
                                px(TextRole::Body.resolve().line_height
                                    + TextRole::Secondary.resolve().line_height)
                                    + ui_px(density_metrics().detail_gap),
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

    pub(crate) fn submission_button(
        batch: &BatchSetupState,
        start_now: bool,
        primary: bool,
        enqueue_state: ActionState,
        palette: Palette,
        window: &Window,
    ) -> Stateful<Div> {
        let included = batch.items.iter().filter(|item| item.included).count();
        let noun = if included == 1 { "job" } else { "jobs" };
        let label = if start_now {
            format!("Start {included} {noun}")
        } else if primary {
            format!("Add {included} {noun} to queue")
        } else {
            "Add to queue".to_owned()
        };
        let block_reason = batch.enqueue_block_reason();
        let mut enqueue = Button::new(
            if start_now {
                "batch-start"
            } else {
                "batch-enqueue"
            },
            &label,
            if primary {
                Tone::Primary
            } else {
                Tone::Standard
            },
        );
        enqueue.state = enqueue_state;
        let enqueue = enqueue
            .render(palette, window)
            .aria_description(block_reason.unwrap_or(if start_now {
                "Add all included jobs and start processing immediately."
            } else {
                "Append all included jobs without changing the queue's current run state."
            }));
        if let Some(reason) = block_reason {
            components::with_tooltip(enqueue, reason, palette)
        } else {
            enqueue
        }
    }
}

#[cfg(windows)]
pub(crate) use view::{body, submission_button};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::batch::BatchItemId;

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
    fn failed_inspection_is_distinct_from_user_exclusion() {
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
        skipped.readiness = BatchReadiness::NeedsAttention;
        assert_eq!(status(&skipped), "Not ready");
    }
}

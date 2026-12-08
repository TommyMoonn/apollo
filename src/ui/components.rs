//! Shared stateless GPUI controls. Callbacks belong to the consuming view.
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

use gpui::{
    Anchor, Animation, AnimationExt, App, Bounds, ClickEvent, Div, ElementId, FocusHandle, Pixels,
    Role, SharedString, Stateful, TextRun, Toggled, Transformation, Window, WindowTextSystem,
    anchored, canvas, div, percentage, prelude::*, px, rgba, svg,
};

use super::design::{
    METRICS as M, Palette, TextRole, checkbox_radius_px, effective_motion, inset_radius_px,
    radius_px, ui_px,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Primary,
    Standard,
    Quiet,
    Destructive,
}

pub use super::icons::IconRole;
use super::icons::SPINNER_PATH;

pub(super) type Click = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// Disabled and busy controls cannot carry an activation callback.
pub enum ActionState {
    Enabled(Click),
    Disabled,
    Busy,
    Selected(Click),
}

/// Busy and alternate labels use the same measured action slot.
pub struct Button<'a> {
    pub id: ElementId,
    pub label: &'a str,
    pub tone: Tone,
    pub state: ActionState,
    pub alternate_labels: &'a [&'a str],
    truncate_label: bool,
}

impl<'a> Button<'a> {
    pub fn new(id: impl Into<ElementId>, label: &'a str, tone: Tone) -> Self {
        Self {
            id: id.into(),
            label,
            tone,
            state: ActionState::Disabled,
            alternate_labels: &[],
            truncate_label: false,
        }
    }

    pub(super) fn truncate_label(mut self) -> Self {
        self.truncate_label = true;
        self
    }

    pub fn measured_width(&self, window: &Window) -> Pixels {
        self.measured_width_with(window.text_system(), None)
    }

    fn horizontal_padding(&self) -> f32 {
        if self.tone == Tone::Quiet {
            M.tight
        } else {
            M.related
        }
    }

    /// Icon-only buttons are square; use this height when measuring their width.
    pub(super) fn minimum_height(&self) -> Pixels {
        control_height()
    }

    pub(super) fn measured_width_with(
        &self,
        text: &WindowTextSystem,
        icon: Option<IconRole>,
    ) -> Pixels {
        let icon_width = if icon.is_some() {
            M.icon_size + M.tight
        } else {
            0.
        };
        (label_width(
            text,
            self.label,
            self.alternate_labels,
            self.horizontal_padding(),
        ) + ui_px(icon_width))
        .max(ui_px(
            M.spinner_size + 2. * (self.horizontal_padding() + M.rule),
        ))
    }

    /// Text action with a leading glyph; uses the same sizing and focus contract.
    pub fn render_leading_icon(
        self,
        icon: IconRole,
        palette: Palette,
        window: &Window,
    ) -> Stateful<Div> {
        self.render_with_icon(palette, window, Some(icon), None, true, false)
    }

    pub fn render(self, palette: Palette, window: &Window) -> Stateful<Div> {
        self.render_with_icon(palette, window, None, None, false, false)
    }

    /// Icon-only actions retain the same semantics and focus treatment as text buttons.
    pub fn render_icon(self, icon: IconRole, palette: Palette, window: &Window) -> Stateful<Div> {
        let label = self.label.to_owned();
        with_tooltip(
            self.render_with_icon(palette, window, None, Some(icon), false, false),
            label,
            palette,
        )
    }

    /// Square action inside a joined control whose outer border owns one pixel per edge.
    pub(super) fn render_joined_icon(
        self,
        icon: IconRole,
        palette: Palette,
        window: &Window,
    ) -> Stateful<Div> {
        let label = self.label.to_owned();
        with_tooltip(
            self.render_with_icon(palette, window, None, Some(icon), false, true),
            label,
            palette,
        )
    }

    fn render_with_icon(
        self,
        palette: Palette,
        window: &Window,
        icon: Option<IconRole>,
        icon_only: Option<IconRole>,
        leading: bool,
        joined: bool,
    ) -> Stateful<Div> {
        let busy = matches!(&self.state, ActionState::Busy);
        let width = (busy || !self.alternate_labels.is_empty())
            .then(|| self.measured_width_with(window.text_system(), icon));
        let vertical_padding = M.tight - if joined { M.rule } else { 0. };
        let height = self.minimum_height() - ui_px(if joined { 2. * M.rule } else { 0. });
        let width = if icon_only.is_some() {
            Some(height)
        } else {
            width
        };
        let padding = if icon_only.is_some() {
            M.tight
        } else {
            self.horizontal_padding()
        };
        let selected = matches!(&self.state, ActionState::Selected(_));
        let click = match self.state {
            ActionState::Enabled(click) | ActionState::Selected(click) => Some(click),
            ActionState::Disabled | ActionState::Busy => None,
        };
        let enabled = click.is_some();
        let primary = self.tone == Tone::Primary && !selected;
        let quiet = self.tone == Tone::Quiet;
        let foreground = if !enabled && !busy {
            palette.disabled()
        } else if primary {
            palette.primary_foreground
        } else {
            palette.foreground
        };
        let pressed_fill = if quiet {
            palette.pressed()
        } else {
            palette.control_pressed()
        };
        let selected_fill = if selected {
            palette.choice_fill(quiet)
        } else {
            pressed_fill
        };
        let background = if selected {
            selected_fill
        } else if primary && (enabled || busy) {
            palette.primary
        } else if quiet {
            // Quiet actions inherit the local surface rather than painting the page over it.
            0
        } else {
            palette.control
        };
        let border = if !enabled && !busy {
            palette.disabled()
        } else if primary {
            palette.primary
        } else if selected {
            palette.foreground
        } else {
            palette.border()
        };
        let mut element = TextRole::Control.apply(
            div()
                .id(self.id)
                .role(Role::Button)
                .aria_label(self.label.to_owned())
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .min_h(height)
                .px(ui_px(padding))
                .py(ui_px(vertical_padding))
                .rounded(radius_px())
                // The focused border replaces the idle border; compensate padding to preserve size.
                .border(ui_px(M.rule))
                .border_color(rgba(if quiet { 0 } else { border }))
                .bg(rgba(background))
                .text_color(rgba(foreground))
                .whitespace_nowrap(),
        );
        element = element.min_w(width.unwrap_or(ui_px(M.spinner_size + 2. * (padding + M.rule))));
        if busy {
            return element
                .aria_description("In progress")
                .child(spinner_icon("busy-icon", foreground));
        }
        let element = if let Some(icon) = icon_only {
            element.w(height).child(
                svg()
                    .path(icon.path())
                    .size(ui_px(16.))
                    .flex_shrink_0()
                    .text_color(rgba(foreground)),
            )
        } else {
            let glyph = |icon: IconRole| {
                svg()
                    .path(icon.path())
                    .size(ui_px(M.icon_size))
                    .flex_shrink_0()
                    .text_color(rgba(foreground))
            };
            element
                .when(icon.is_some() && !leading, |element| {
                    element.justify_between()
                })
                .when(leading, |element| element.gap(ui_px(M.tight)))
                .children(icon.filter(|_| leading).map(glyph))
                .child(
                    div()
                        .relative()
                        .top(control_text_offset(window))
                        .min_w_0()
                        .when(self.truncate_label, |label| label.truncate())
                        .child(self.label.to_owned()),
                )
                .children(
                    icon.filter(|_| !leading)
                        .map(|icon| glyph(icon).ml(ui_px(M.tight))),
                )
        };
        let Some(click) = click else {
            return element;
        };
        let hover = if primary {
            palette.primary_hover()
        } else if selected {
            selected_fill
        } else if quiet {
            palette.hover()
        } else {
            palette.control_hover()
        };
        let pressed = if primary {
            palette.primary_pressed()
        } else {
            selected_fill
        };
        let destructive = self.tone == Tone::Destructive;
        let element = element
            .tab_index(0)
            .cursor_pointer()
            .hover(move |style| style.bg(rgba(hover)))
            .active(move |style| {
                let style = style.bg(rgba(pressed));
                if destructive {
                    style.border_color(rgba(palette.destructive_border))
                } else {
                    style
                }
            });
        let focus_style = move |style: gpui::StyleRefinement| {
            style
                .border(ui_px(M.focus_width))
                .px(ui_px(padding - (M.focus_width - M.rule)))
                .py(ui_px(vertical_padding - (M.focus_width - M.rule)))
                .border_color(rgba(if primary {
                    palette.primary_foreground
                } else {
                    palette.foreground
                }))
        };
        element.focus_visible(focus_style).on_click(click)
    }
}

fn label_width(
    text: &WindowTextSystem,
    label: &str,
    alternatives: &[&str],
    padding: f32,
) -> Pixels {
    reserve_label_width(label, alternatives, padding, |label| {
        text_width(text, TextRole::Control, label)
    })
}

pub(super) fn text_width(text: &WindowTextSystem, role: TextRole, label: &str) -> Pixels {
    px(super::design::cached_text_width(role, label, || {
        let typography = role.resolve();
        let run = TextRun {
            len: label.len(),
            font: typography.font(),
            color: rgba(Palette::DARK.foreground).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        f32::from(
            text.layout_line(label, px(typography.size), &[run], None)
                .width
                .ceil(),
        )
    }))
}

pub(super) fn control_text_offset(window: &Window) -> Pixels {
    text_center_offset(TextRole::Control, window)
}

/// Center a stable capital-height reference instead of the font's full line box.
/// GPUI caches the reference layout for the resolved font and size.
pub(super) fn text_center_offset(role: TextRole, window: &Window) -> Pixels {
    let offset = super::design::cached_text_offset(role, || {
        let typography = role.resolve();
        let text = window.text_system();
        let size = px(typography.size);
        let font = typography.font();
        let cap_height = text.cap_height(text.resolve_font(&font), size);
        if cap_height <= ui_px(0.) {
            return 0.;
        }
        let line = text.layout_line(
            "H",
            size,
            &[TextRun {
                len: 1,
                font,
                color: rgba(Palette::DARK.foreground).into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            }],
            None,
        );
        // Leave enough padding for descenders and accents at large font sizes.
        let limit = ui_px(M.tight - M.rule);
        f32::from(((cap_height - line.ascent + line.descent) / 2.).clamp(-limit, limit))
    });
    // Device scale can change when the window moves to another monitor.
    window.pixel_snap(px(offset))
}

fn reserve_label_width(
    label: &str,
    alternatives: &[&str],
    padding: f32,
    mut measure: impl FnMut(&str) -> Pixels,
) -> Pixels {
    std::iter::once(label)
        .chain(alternatives.iter().copied())
        // GPUI rounds intrinsic text width up to logical pixels.
        .map(|label| measure(label).ceil())
        .fold(ui_px(0.), |a, b| a.max(b))
        + ui_px(2. * (padding + M.rule))
}

/// Icon and visible label share the regular action contract. Keep the label for keyboard and assistive access.
pub fn icon_action(
    button: Button<'_>,
    icon: IconRole,
    palette: Palette,
    window: &Window,
) -> Stateful<Div> {
    button.render_with_icon(palette, window, Some(icon), None, false, false)
}

/// Shared minimum control height in effective logical pixels.
pub(super) fn control_height() -> Pixels {
    ui_px(M.compact_height)
        .max(px(TextRole::Control.resolve().line_height) + ui_px(2. * (M.tight + M.rule)))
}

/// All settings steppers use one measured editor width, including signed
/// fractional values. Longer custom dimensions can scroll within the editor.
pub(super) fn number_editor_width(window: &Window) -> Pixels {
    ui_px(56.).max(
        text_width(window.text_system(), TextRole::Control, "-70.0") + ui_px(2. * M.compact + 2.),
    )
}

/// Shared numeric unit column. Reserve the widest unit in the group so the
/// control bodies line up. Units start at the same compact gap after the editor;
/// any unused column space stays after the unit, not between it and the editor.
pub(super) fn number_unit_width(window: &Window, units: &[&str]) -> Pixels {
    units.iter().fold(px(0.), |width, unit| {
        width.max(text_width(window.text_system(), TextRole::Control, unit))
    })
}

pub(super) fn number_with_unit(
    control: impl IntoElement,
    unit: &'static str,
    unit_width: Pixels,
    palette: Palette,
    window: &Window,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap(ui_px(M.tight))
        .child(control)
        .child(
            TextRole::Control
                .apply(div())
                .w(unit_width)
                .text_left()
                .relative()
                .top(control_text_offset(window))
                .text_color(rgba(palette.secondary()))
                .child(unit),
        )
}

/// The shared joined shell keeps the field and both buttons the same size.
pub(super) fn number_stepper(
    decrement: Stateful<Div>,
    field: impl IntoElement,
    increment: Stateful<Div>,
    palette: Palette,
    window: &Window,
) -> Div {
    let height = control_height() - ui_px(2. * M.rule);
    let divider = || {
        div()
            .w(ui_px(M.rule))
            .h(height)
            .flex_shrink_0()
            .bg(rgba(palette.separator()))
    };
    div()
        .flex()
        .items_center()
        .flex_shrink_0()
        .rounded(radius_px())
        .border(ui_px(M.rule))
        .border_color(rgba(palette.border()))
        .bg(rgba(palette.control))
        .overflow_hidden()
        .child(decrement.rounded(inset_radius_px(M.rule)))
        .child(divider())
        .child(
            div()
                .w(number_editor_width(window))
                .flex_shrink_0()
                .child(field),
        )
        .child(divider())
        .child(increment.rounded(inset_radius_px(M.rule)))
}

pub fn selector(items: impl IntoIterator<Item = Stateful<Div>>) -> Div {
    div()
        .flex()
        .flex_wrap()
        .max_w_full()
        .items_center()
        .gap(ui_px(M.compact))
        .children(items)
}

pub(super) const SEGMENTED_PADDING: f32 = 2.;

/// Joined settings choices, with the same button focus and interaction contract.
pub(super) fn segmented_selector(
    items: impl IntoIterator<Item = Stateful<Div>>,
    palette: Palette,
) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .max_w_full()
        .gap(ui_px(1.))
        .p(ui_px(SEGMENTED_PADDING))
        .rounded(radius_px())
        .border(ui_px(M.rule))
        .border_color(rgba(palette.border()))
        .bg(rgba(palette.control))
        .children(
            items
                .into_iter()
                .map(|item| item.rounded(inset_radius_px(SEGMENTED_PADDING + M.rule))),
        )
}

/// Paint-only entry feedback. Keep element identity stable across policy changes;
/// GPUI snaps one-shot animations to their end when reduced motion is enabled.
pub(super) fn fade_in<E: Styled + IntoElement + 'static>(
    element: E,
    id: impl Into<ElementId>,
    duration_ms: u64,
    initial_opacity: f32,
) -> impl IntoElement {
    element.with_animation(
        id,
        Animation::new(Duration::from_millis(duration_ms.max(1)))
            .with_easing(|progress| 1. - (1. - progress).powi(2)),
        move |element, progress| {
            element.opacity(if duration_ms == 0 {
                1.
            } else {
                initial_opacity + (1. - initial_opacity) * progress
            })
        },
    )
}

pub fn selectable_row(button: Button<'_>, palette: Palette, window: &Window) -> Stateful<Div> {
    button
        .render(palette, window)
        .w_full()
        .min_h(ui_px(M.row_height))
        .justify_start()
}

pub fn heading(label: impl Into<gpui::SharedString>) -> Div {
    TextRole::SectionHeading.apply(div()).child(label.into())
}

/// Keep operation headings aligned, whether or not they have trailing actions.
pub(super) fn section_header(
    label: &'static str,
    actions: impl IntoIterator<Item = Stateful<Div>>,
) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .flex_wrap()
        .gap(ui_px(M.compact))
        .min_h(ui_px(M.compact_height))
        .child(
            heading(label)
                .flex()
                .items_center()
                .min_h(ui_px(M.compact_height)),
        )
        .child(selector(actions).max_w_full())
}

#[derive(Clone, Copy)]
pub(super) enum TrackChoice {
    Multiple,
    Single,
}

/// Share track identity and selection styling; the caller owns row fill and accessories.
pub(super) fn track_choice(
    id: impl Into<ElementId>,
    kind: TrackChoice,
    title: String,
    metadata: String,
    selected: bool,
    palette: Palette,
    click: Option<Click>,
) -> Stateful<Div> {
    let (role, outer_radius, inner_radius) = match kind {
        TrackChoice::Multiple => (
            Role::CheckBox,
            checkbox_radius_px(16.),
            checkbox_radius_px(8.),
        ),
        TrackChoice::Single => (Role::RadioButton, ui_px(8.), ui_px(4.)),
    };
    let accessible = format!("{title}, {metadata}");
    let marker = div()
        .size(ui_px(16.))
        .flex_shrink_0()
        .rounded(outer_radius)
        .border(ui_px(M.rule))
        .border_color(rgba(if selected {
            palette.foreground
        } else {
            palette.border()
        }))
        .flex()
        .items_center()
        .justify_center()
        .when(selected, |marker| {
            marker.child(
                div()
                    .size(ui_px(8.))
                    .rounded(inner_radius)
                    .bg(rgba(palette.foreground)),
            )
        });
    let mut row = div()
        .id(id)
        .role(role)
        .aria_label(accessible.clone())
        .aria_toggled(if selected {
            Toggled::True
        } else {
            Toggled::False
        })
        .flex()
        .items_center()
        .gap(ui_px(M.compact))
        .min_w_0()
        .rounded(radius_px())
        .border(ui_px(M.rule))
        .border_color(rgba(0))
        .px(ui_px(M.compact))
        .py(ui_px(super::design::density_metrics().track_padding))
        .min_h(ui_px(16. + 2. * (M.compact + M.rule)))
        .child(marker)
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(TextRole::Body.apply(div()).truncate().child(title))
                .child(
                    TextRole::Secondary
                        .apply(div())
                        .text_color(rgba(palette.secondary()))
                        .truncate()
                        .child(metadata),
                ),
        );
    if let Some(click) = click {
        row = row
            .tab_index(0)
            .cursor_pointer()
            .focus_visible(move |style| style.border_color(rgba(palette.foreground)))
            .on_click(click);
    }
    with_tooltip(row, accessible, palette)
}

pub(super) const THEME_PREVIEW_WIDTH: f32 = 224.;

/// A stable-sized, keyboard-selectable visual choice. The caller owns the
/// thumbnail and the persisted value; selection never changes card geometry.
pub(super) fn preview_choice(
    id: impl Into<ElementId>,
    label: &str,
    thumbnail: Div,
    selected: bool,
    click: Option<Click>,
    palette: Palette,
) -> Stateful<Div> {
    let mut card = div()
        .id(id)
        .role(Role::RadioButton)
        .aria_label(label.to_owned())
        .aria_toggled(if selected {
            Toggled::True
        } else {
            Toggled::False
        })
        .flex()
        .flex_col()
        .gap(ui_px(M.compact))
        .w(ui_px(THEME_PREVIEW_WIDTH))
        .max_w_full()
        .min_w_0()
        .flex_shrink_0()
        .rounded(radius_px())
        .border(ui_px(M.rule))
        .border_color(rgba(if selected {
            palette.foreground
        } else {
            palette.border()
        }))
        .p(ui_px(M.compact))
        .bg(rgba(palette.control))
        .child(thumbnail)
        .child(
            TextRole::Control
                .apply(div())
                .min_w_0()
                .truncate()
                .child(label.to_owned()),
        );
    if let Some(click) = click {
        card = card
            .tab_index(0)
            .cursor_pointer()
            .hover(move |style| style.bg(rgba(palette.control_hover())))
            .focus_visible(move |style| style.border_color(rgba(palette.foreground)))
            .on_click(click);
    }
    with_tooltip(card, label.to_owned(), palette)
}

fn separator_line(color: u32) -> Div {
    div()
        .w_full()
        .h(ui_px(M.rule))
        .flex_shrink_0()
        .bg(rgba(color))
}

pub fn separator(palette: Palette) -> Div {
    separator_line(palette.separator())
}

/// Settings section boundaries are decorative, not control outlines.
pub(super) fn section_separator(palette: Palette) -> Div {
    separator_line(palette.section_separator())
}

#[derive(Clone, Copy)]
pub enum StatusIcon {
    Completed,
    Failed,
    Cancelled,
}

pub fn status(
    icon: Option<StatusIcon>,
    label: impl Into<gpui::SharedString>,
    palette: Palette,
    window: &Window,
    details: Option<Stateful<Div>>,
) -> Div {
    div()
        .flex()
        .items_center()
        .flex_shrink_0()
        .gap(ui_px(M.compact))
        .whitespace_nowrap()
        .text_color(rgba(palette.foreground))
        .child(
            div()
                .flex()
                .items_center()
                .gap(ui_px(M.tight))
                .children(icon.map(|icon| {
                    svg()
                        .path(match icon {
                            StatusIcon::Completed => IconRole::Completed.path(),
                            StatusIcon::Failed => IconRole::Failed.path(),
                            StatusIcon::Cancelled => IconRole::Cancelled.path(),
                        })
                        .size(window.pixel_snap(ui_px(16.)))
                        .flex_shrink_0()
                        .text_color(rgba(match icon {
                            StatusIcon::Completed => palette.status_positive,
                            StatusIcon::Failed => palette.status_negative,
                            StatusIcon::Cancelled => palette.secondary(),
                        }))
                }))
                .child(
                    TextRole::Status
                        .apply(div())
                        .when(icon.is_some(), |label| {
                            label.relative().top(control_text_offset(window))
                        })
                        .child(label.into()),
                ),
        )
        .children(details)
}

pub fn inline_message(message: impl Into<gpui::SharedString>, palette: Palette) -> Div {
    TextRole::Body
        .apply(div())
        .text_color(rgba(palette.secondary()))
        .w_full()
        .min_w_0()
        .whitespace_normal()
        .child(message.into())
}

fn message_block(title: &str, message: &str, palette: Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .w_full()
        .min_w_0()
        .gap(ui_px(M.tight))
        .child(heading(title.to_owned()).text_color(rgba(palette.foreground)))
        .child(inline_message(message.to_owned(), palette))
}

/// Full-body states share the same center and readable content width. Inline
/// validation and confirmation copy deliberately retain their own alignment.
pub fn centered_content(content: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_auto()
        .flex_shrink_0()
        .w_full()
        .min_w_0()
        .items_center()
        .justify_center()
        .py(ui_px(M.related))
        .child(content)
}

#[derive(Clone, Copy)]
pub enum StateIcon {
    Queue,
    Unavailable,
    Error,
}

pub fn centered_state(
    icon: StateIcon,
    title: impl Into<SharedString>,
    message: impl Into<SharedString>,
    action: Option<Stateful<Div>>,
    palette: Palette,
) -> Div {
    let path = match icon {
        StateIcon::Queue => IconRole::Queue.path(),
        StateIcon::Unavailable => IconRole::Unavailable.path(),
        StateIcon::Error => IconRole::Error.path(),
    };
    centered_content(
        div()
            .flex()
            .flex_col()
            .items_center()
            .w_full()
            .min_w_0()
            .max_w(ui_px(M.state_content_max_width))
            .gap(ui_px(M.compact))
            .child(
                svg()
                    .path(path)
                    .size(ui_px(M.state_icon_size))
                    .text_color(rgba(palette.secondary())),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .min_w_0()
                    .gap(ui_px(M.tight))
                    .child(
                        heading(title)
                            .text_center()
                            .text_color(rgba(palette.foreground)),
                    )
                    .child(inline_message(message, palette).text_center()),
            )
            .children(action.map(|action| div().mt(ui_px(M.tight)).child(action))),
    )
}

/// Only the rotation changes; the static icon has the same size and meaning.
fn spinner_icon(id: &'static str, color: u32) -> gpui::AnyElement {
    let icon = svg()
        .path(SPINNER_PATH)
        .size(ui_px(M.spinner_size))
        .flex_shrink_0()
        .text_color(rgba(color));
    let cycle = effective_motion().spinner_ms;
    if cycle != 0 {
        // A new duration gets a new animation state, not a stale phase from the old cycle.
        icon.with_animation(
            (id, cycle),
            Animation::new(Duration::from_millis(cycle))
                .repeat_synced()
                .with_max_fps(60.),
            |icon, delta| icon.with_transformation(Transformation::rotate(percentage(delta))),
        )
        .into_any_element()
    } else {
        icon.into_any_element()
    }
}

/// Render only for outstanding work. The name remains available to assistive technology.
pub fn spinner(id: impl Into<ElementId>, label: &str, palette: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::ProgressIndicator)
        .aria_label(label.to_owned())
        .aria_description("In progress")
        .flex()
        .items_center()
        .justify_center()
        .gap(ui_px(M.compact))
        .min_h(ui_px(M.compact_height))
        .child(spinner_icon("spin", palette.foreground))
        .child(TextRole::Status.apply(div()).child(label.to_owned()))
}

/// Center first-content loading within the same flex region used by its ready view.
pub fn centered_spinner(id: impl Into<ElementId>, label: &str, palette: Palette) -> Div {
    centered_content(spinner(id, label, palette))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ProgressState<'a> {
    Idle,
    Waiting(&'a str),
    Active {
        label: &'a str,
        fraction: Option<f32>,
    },
}

fn determinate_fraction(fraction: Option<f32>) -> Option<f32> {
    fraction
        .filter(|value| value.is_finite())
        .map(|value| value.clamp(0., 1.))
}

/// Shared measured track. The owner supplies adjacent visible progress text.
pub(super) fn progress_track(
    id: impl Into<ElementId>,
    label: &str,
    fraction: f32,
    palette: Palette,
) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::ProgressIndicator)
        .aria_label(label.to_owned())
        .aria_numeric_value(f64::from(fraction) * 100.)
        .aria_min_numeric_value(0.)
        .aria_max_numeric_value(100.)
        .w_full()
        .h(ui_px(M.tight))
        .bg(rgba(palette.track()))
        .child(
            div()
                .h_full()
                .w(gpui::relative(fraction))
                .bg(rgba(palette.progress)),
        )
}

/// Allocate the same footprint for idle, waiting, indeterminate and determinate progress.
pub fn progress(id: impl Into<ElementId>, state: ProgressState<'_>, palette: Palette) -> Div {
    let region = div()
        .flex()
        .flex_col()
        .w_full()
        .flex_shrink_0()
        .h(ui_px(M.progress_height))
        .justify_center();
    match state {
        ProgressState::Idle => region,
        ProgressState::Waiting(label) => region.child(
            TextRole::Status
                .apply(div())
                .text_center()
                .child(label.to_owned()),
        ),
        ProgressState::Active { label, fraction } => match determinate_fraction(fraction) {
            None => region.child(spinner(id, label, palette)),
            Some(fraction) => region.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(ui_px(M.tight))
                    .w_full()
                    .child(
                        TextRole::Status
                            .apply(div())
                            .text_center()
                            .child(format!("{label} · {}%", (fraction * 100.).floor() as u32)),
                    )
                    .child(progress_track(id, label, fraction, palette)),
            ),
        },
    }
}

pub fn action_bar(palette: Palette, actions: impl IntoIterator<Item = Stateful<Div>>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(ui_px(M.action_inset))
        .child(separator(palette))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_end()
                .min_h(ui_px(M.primary_height))
                .gap(ui_px(M.action_gap))
                .children(actions),
        )
}

/// A compact binary control. The caller owns its value and activation permission.
pub fn toggle_switch(
    id: impl Into<ElementId>,
    label: &str,
    on: bool,
    click: Option<Click>,
    palette: Palette,
) -> Stateful<Div> {
    let enabled = click.is_some();
    let ink = if enabled {
        palette.primary
    } else {
        palette.disabled()
    };
    let off_ink = if enabled {
        palette.secondary()
    } else {
        palette.disabled()
    };
    // Retarget from the current thumb position; the logical state is immediate.
    let spring = super::motion::detail_spring(if on { 1. } else { 0. }, !enabled, 0.005);
    let track = div()
        .w(ui_px(40.))
        .h(ui_px(22.))
        .flex_shrink_0()
        .rounded_full()
        .border(ui_px(M.rule))
        .border_color(rgba(if on { ink } else { off_ink }))
        .bg(rgba(if on { ink } else { palette.control }))
        .flex()
        .items_center()
        .px(ui_px(3.))
        .child(
            div()
                .size(ui_px(14.))
                .rounded_full()
                .bg(rgba(if on {
                    palette.primary_foreground
                } else {
                    off_ink
                }))
                .with_spring("switch-thumb", spring, |thumb, progress| {
                    thumb.relative().left(ui_px(18.) * progress.clamp(0., 1.))
                }),
        );
    let mut control = div()
        .id(id)
        .role(Role::Switch)
        .aria_label(label.to_owned())
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .w(ui_px(48.))
        .h(ui_px(M.compact_height))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(radius_px())
        // Reserve focus geometry so neither the track nor the thumb moves on focus.
        .border(ui_px(M.focus_width))
        .border_color(rgba(0))
        .child(track);
    if let Some(click) = click {
        control = control
            .tab_index(0)
            .cursor_pointer()
            .hover(move |style| style.bg(rgba(palette.hover())))
            .active(move |style| style.bg(rgba(palette.pressed())))
            .focus_visible(move |style| style.border_color(rgba(palette.foreground)))
            .on_click(click);
    }
    with_help_tooltip(
        control,
        format!("{}: {}", label, if on { "On" } else { "Off" }),
        true,
        palette,
    )
}

/// Keep warning indicators aligned and sized consistently across surfaces.
pub(super) fn warning_slot_size(window: &Window) -> Pixels {
    window.pixel_snap(ui_px(20.))
}

pub(super) fn warning_indicator(role: TextRole, palette: Palette, window: &Window) -> Div {
    div()
        .size(warning_slot_size(window))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .child(
            svg()
                .path(IconRole::Warning.path())
                .size(window.pixel_snap(ui_px(16.)))
                .flex_shrink_0()
                .relative()
                .top(-text_center_offset(role, window))
                .text_color(rgba(palette.status_pending)),
        )
}

// Keep GPUI's native hover delay and dismissal. Its tooltip API places views at the
// pointer, so the view itself uses a window-space anchor measured during prepaint.
struct TooltipContent {
    bounds: Option<Bounds<Pixels>>,
    text: String,
    palette: Palette,
}

type TooltipState = Rc<RefCell<TooltipContent>>;

thread_local! {
    static HELP_TOOLTIPS: Cell<crate::settings::HelpTooltips> = const { Cell::new(crate::settings::HelpTooltips::Default) };
}

pub(super) fn apply_help_tooltips(preference: crate::settings::HelpTooltips) {
    HELP_TOOLTIPS.set(preference);
}

/// Opt in only for nonessential help. The ordinary tooltip path is unaffected
/// so errors, full paths, truncated text and icon-only action names remain available.
pub(super) fn with_help_tooltip(
    trigger: Stateful<Div>,
    text: impl Into<String>,
    redundant: bool,
    palette: Palette,
) -> Stateful<Div> {
    if HELP_TOOLTIPS.get().show(redundant) {
        with_tooltip(trigger, text, palette)
    } else {
        trigger
    }
}

pub(super) fn with_tooltip(
    trigger: Stateful<Div>,
    text: impl Into<String>,
    palette: Palette,
) -> Stateful<Div> {
    let text = text.into();
    let current = Rc::new(RefCell::new(Rc::new(RefCell::new(TooltipContent {
        bounds: None,
        text: text.clone(),
        palette,
    }))));
    trigger
        .relative()
        .child(
            canvas(
                {
                    let current = Rc::clone(&current);
                    move |bounds, window, _| {
                        // The trigger's element state survives relayout and updates the
                        // content of a tooltip that is already visible.
                        let state = window.with_global_id("tooltip-anchor".into(), |id, window| {
                            window.with_element_state(id, |state: Option<TooltipState>, _| {
                                let content = TooltipContent {
                                    bounds: Some(bounds),
                                    text,
                                    palette,
                                };
                                let state = if let Some(state) = state {
                                    *state.borrow_mut() = content;
                                    state
                                } else {
                                    Rc::new(RefCell::new(content))
                                };
                                (Rc::clone(&state), state)
                            })
                        });
                        *current.borrow_mut() = state;
                    }
                },
                |_, (), _, _| {},
            )
            .absolute()
            .top_0()
            .bottom_0()
            .left_0()
            .right_0(),
        )
        .tooltip(move |_, cx| cx.new(|_| Tooltip(Rc::clone(&current.borrow()))).into())
}

struct Tooltip(TooltipState);

impl gpui::Render for Tooltip {
    fn render(&mut self, window: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        let content = self.0.borrow();
        let gutter = ui_px(M.compact);
        let surface = div()
            .max_w(ui_px(340.).min((window.viewport_size().width - gutter * 2.).max(px(0.))))
            .p(ui_px(M.compact))
            .rounded(radius_px())
            .bg(rgba(content.palette.popover))
            .border(ui_px(M.rule))
            .border_color(rgba(content.palette.border()))
            .child(
                TextRole::Secondary
                    .apply(div())
                    .text_color(rgba(content.palette.foreground))
                    .whitespace_normal()
                    .child(content.text.clone()),
            );
        // Fit the padded footprint, not the painted border. GPUI may clamp the
        // footprint to the window edge; the transparent gutter stays inside it.
        let surface = div().p(gutter).child(surface);
        if let Some(bounds) = content.bounds {
            anchored()
                .anchor(Anchor::TopCenter)
                .attach(bounds, Anchor::BottomCenter)
                .child(surface)
                .into_any_element()
        } else {
            surface.into_any_element()
        }
    }
}

/// Focus and presentation for a two-action modal confirmation. The caller owns
/// the pending decision and restores the invoking control when it settles.
pub struct ConfirmationModal {
    cancel_focus: FocusHandle,
    confirm_focus: FocusHandle,
}

impl ConfirmationModal {
    pub fn new(cx: &App) -> Self {
        Self {
            cancel_focus: cx.focus_handle().tab_stop(true).tab_index(0),
            confirm_focus: cx.focus_handle().tab_stop(true).tab_index(0),
        }
    }

    pub fn focus_cancel(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.cancel_focus, cx);
    }

    /// With exactly two actions, Tab and Shift+Tab both alternate between them.
    pub fn cycle_focus(&self, window: &mut Window, cx: &mut App) {
        let next = if self.cancel_focus.is_focused(window) {
            &self.confirm_focus
        } else {
            &self.cancel_focus
        };
        window.focus(next, cx);
    }

    pub fn render(
        &self,
        title: &str,
        message: &str,
        cancel: Button<'_>,
        confirm: Button<'_>,
        palette: Palette,
        window: &Window,
    ) -> gpui::Deferred {
        self.render_body(
            title,
            message,
            message_block(title, message, palette),
            [cancel, confirm],
            palette,
            window,
        )
    }

    /// Reserve a feedback slot so a rejected keystroke cannot resize or move
    /// the modal. Keep the instruction visible while showing a specific error.
    pub fn render_with_feedback(
        &self,
        title: &str,
        message: &str,
        feedback: Option<&str>,
        actions: [Button<'_>; 2],
        palette: Palette,
        window: &Window,
    ) -> gpui::Deferred {
        let description =
            feedback.map_or_else(|| message.to_owned(), |error| format!("{message} {error}"));
        let body = message_block(title, message, palette).child(
            TextRole::Secondary
                .apply(div())
                .id("confirmation-feedback")
                .w_full()
                .min_w_0()
                .h(px(TextRole::Secondary.resolve().line_height * 2.))
                .flex_shrink_0()
                .overflow_y_scroll()
                .text_color(rgba(palette.status_negative))
                .child(feedback.unwrap_or_default().to_owned()),
        );
        self.render_body(title, &description, body, actions, palette, window)
    }

    fn render_body(
        &self,
        title: &str,
        description: &str,
        body: Div,
        [cancel, confirm]: [Button<'_>; 2],
        palette: Palette,
        window: &Window,
    ) -> gpui::Deferred {
        // Full-window hitbox blocks pointer and scroll interaction with the page.
        // Absolute positioning keeps the page's layout and scroll state intact.
        gpui::deferred(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left_0()
                .right_0()
                .occlude()
                .bg(rgba(palette.modal_scrim()))
                .flex()
                .items_center()
                .justify_center()
                .p(ui_px(M.focal))
                .child(fade_in(
                    div()
                        .id("confirmation-modal")
                        .role(Role::AlertDialog)
                        .aria_label(title.to_owned())
                        .aria_description(description.to_owned())
                        .tab_group()
                        .w_full()
                        .max_w(ui_px(M.state_content_max_width))
                        .max_h_full()
                        .overflow_y_scroll()
                        .rounded(radius_px())
                        .border(ui_px(M.rule))
                        .border_color(rgba(palette.border()))
                        .bg(rgba(palette.popover))
                        .p(ui_px(M.focal))
                        .flex()
                        .flex_col()
                        .gap(ui_px(M.focal))
                        .child(body.flex_shrink_0())
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .justify_end()
                                .items_center()
                                .flex_shrink_0()
                                .gap(ui_px(M.action_gap))
                                .child(
                                    cancel
                                        .render(palette, window)
                                        .track_focus(&self.cancel_focus),
                                )
                                .child(
                                    confirm
                                        .render(palette, window)
                                        .track_focus(&self.confirm_focus),
                                ),
                        ),
                    "confirmation-entry",
                    effective_motion().detail_ms,
                    0.25,
                )),
        )
        .with_priority(10)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_font_requests_medium_and_tabular_figures() {
        let font = TextRole::Control.resolve().font();
        assert_eq!(font.family.as_str(), "Geist");
        assert_eq!(font.weight, gpui::FontWeight::MEDIUM);
        assert!(
            font.features
                .tag_value_list()
                .iter()
                .any(|(tag, value)| tag == "tnum" && *value == 1)
        );
        let brand = TextRole::Wordmark.resolve().font();
        assert_eq!(brand.family.as_str(), "Fira Code");
        assert_eq!(brand.weight, gpui::FontWeight::NORMAL);
        assert!(brand.features.tag_value_list().is_empty());
    }

    #[test]
    fn reserved_width_uses_widest_complete_label_and_rounds_up() {
        let measure = |label: &str| match label {
            "Open files" => ui_px(61.2),
            "Change file" => ui_px(89.5),
            "変更ファイル 🗂" => ui_px(116.1),
            _ => panic!("unexpected label"),
        };
        let alternatives = ["Open files", "Change file", "変更ファイル 🗂"];
        for label in alternatives {
            let width = reserve_label_width(label, &alternatives, M.related, measure);
            assert_eq!(width, ui_px(117. + 2. * (M.related + M.rule)));
        }
        assert_eq!(
            reserve_label_width("Open files", &[], M.related, measure),
            ui_px(62. + 2. * (M.related + M.rule))
        );
    }

    #[test]
    fn queue_label_reservation_is_stable_until_the_count_needs_more_space() {
        // Distinct sample widths exercise the reservation policy, not a particular font's metrics.
        let measure = |label: &str| match label {
            "Queue" => ui_px(40.3),
            "Queue (1)" => ui_px(60.8),
            "Queue (99)" => ui_px(69.4),
            "Queue (1000)" => ui_px(84.1),
            _ => panic!("unexpected label"),
        };
        let alternatives = ["Queue", "Queue (99)"];
        let reserved = reserve_label_width("Queue", &alternatives, M.related, measure);
        for count in [0, 1, 99] {
            let label = crate::ui::queue_count_label(count);
            assert_eq!(
                reserve_label_width(&label, &alternatives, M.related, measure),
                reserved
            );
        }
        let label = crate::ui::queue_count_label(1000);
        assert!(reserve_label_width(&label, &alternatives, M.related, measure) > reserved);
    }

    #[test]
    fn progress_uses_only_finite_measured_fractions() {
        for fraction in [
            None,
            Some(f32::NAN),
            Some(f32::INFINITY),
            Some(f32::NEG_INFINITY),
        ] {
            assert_eq!(determinate_fraction(fraction), None);
        }
        for (input, expected) in [(-0.1, 0.), (0., 0.), (0.42, 0.42), (1.1, 1.)] {
            assert_eq!(determinate_fraction(Some(input)), Some(expected));
        }
    }

    #[test]
    fn button_height_fits_line_and_padding_in_every_state() {
        for tone in [
            Tone::Primary,
            Tone::Standard,
            Tone::Quiet,
            Tone::Destructive,
        ] {
            let mut button = Button::new("test", "Label", tone);
            let height = button.minimum_height();
            assert!(
                height
                    >= (px(TextRole::Control.resolve().line_height)
                        + ui_px(2. * (M.tight + M.rule)))
            );
            for state in [
                ActionState::Busy,
                ActionState::Enabled(Box::new(|_, _, _| {})),
                ActionState::Selected(Box::new(|_, _, _| {})),
            ] {
                button.state = state;
                assert_eq!(button.minimum_height(), height);
            }
        }
    }
}

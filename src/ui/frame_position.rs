//! GPUI position scrubber. The draft remains authoritative; this view owns only pointer/focus state.
use std::{cell::Cell, rc::Rc};

use gpui::{
    Bounds, Context, CursorStyle, EventEmitter, FocusHandle, MouseButton, Pixels, Role, Window,
    div, prelude::*, relative, rgba,
};

use super::{
    design::{METRICS as M, Palette, radius_px, ui_px},
    motion::DragFrame,
};
use crate::{app::frame_capture::PositionSettle, frame_capture::model::FrameTimestamp};

pub(super) struct Scrubbed(pub i64, pub PositionSettle);

pub(super) struct Scrubber {
    focus: FocusHandle,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    value: i64,
    maximum: i64,
    enabled: bool,
    dragging: bool,
    drag_frame: DragFrame<i64>,
    palette: Palette,
}
impl EventEmitter<Scrubbed> for Scrubber {}

impl Scrubber {
    pub(super) fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle().tab_stop(true).tab_index(0),
            bounds: Rc::new(Cell::new(None)),
            value: 0,
            maximum: 0,
            enabled: false,
            dragging: false,
            drag_frame: DragFrame::default(),
            palette: Palette::DARK,
        }
    }
    pub(super) fn sync(&mut self, value: i64, maximum: i64, enabled: bool, palette: Palette) {
        self.maximum = maximum.max(0);
        self.value = value.clamp(0, self.maximum);
        self.enabled = enabled && maximum > 0;
        self.palette = palette;
        if !self.enabled {
            self.dragging = false;
            let _ = self.drag_frame.cancel();
        }
    }
    fn pointer_value(&self, x: Pixels) -> Option<i64> {
        let bounds = self.bounds.get()?;
        let width = f32::from(bounds.size.width);
        if width <= 0. {
            return None;
        }
        let fraction = (f32::from(x - bounds.origin.x) / width).clamp(0., 1.);
        Some((f64::from(fraction) * self.maximum as f64).round() as i64)
    }
    fn edit(&mut self, value: i64, settle: PositionSettle, cx: &mut Context<Self>) {
        if !self.enabled {
            return;
        }
        if settle == PositionSettle::Immediate {
            self.dragging = false;
            let _ = self.drag_frame.cancel();
        }
        let value = value.clamp(0, self.maximum);
        if value != self.value || settle == PositionSettle::Immediate {
            self.value = value;
            cx.emit(Scrubbed(value, settle));
            cx.notify();
        }
    }
    fn drag_to(&mut self, x: Pixels, window: &mut Window, cx: &mut Context<Self>) {
        let Some(value) = self.pointer_value(x) else {
            return;
        };
        if self.drag_frame.push(value) {
            cx.on_next_frame(window, |view, _, cx| {
                let Some(value) = view.drag_frame.take() else {
                    return;
                };
                if view.dragging && view.enabled {
                    view.edit(value, PositionSettle::Debounced, cx);
                }
            });
        }
    }
    fn release(&mut self, x: Pixels, cx: &mut Context<Self>) {
        if self.dragging {
            self.dragging = false;
            let pending = self.drag_frame.cancel();
            self.edit(
                self.pointer_value(x).or(pending).unwrap_or(self.value),
                PositionSettle::Immediate,
                cx,
            );
        }
    }
}

impl Render for Scrubber {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let fraction = if self.maximum > 0 {
            (self.value as f64 / self.maximum as f64) as f32
        } else {
            0.
        };
        let bounds = self.bounds.clone();
        div()
            .on_children_prepainted(move |children, _, _| {
                bounds.set(children.first().copied());
            })
            .id("frame-position-scrubber")
            .role(Role::Slider)
            .aria_label("Frame position")
            .aria_value(FrameTimestamp::from_milliseconds(self.value).to_string())
            .aria_numeric_value(self.value as f64)
            .aria_min_numeric_value(0.)
            .aria_max_numeric_value(self.maximum as f64)
            .w_full()
            .min_w_0()
            .h(ui_px(M.compact_height))
            .flex()
            .items_center()
            .px(ui_px(M.compact))
            .rounded(radius_px())
            .border(ui_px(M.rule))
            .border_color(rgba(0))
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(ui_px(M.tight))
                    .rounded(ui_px(M.tight))
                    .bg(rgba(palette.track()))
                    .child(
                        div()
                            .h_full()
                            .w(relative(fraction))
                            .rounded(ui_px(M.tight))
                            .bg(rgba(palette.secondary())),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(relative(fraction))
                            .top(ui_px((M.tight - M.icon_size) / 2.))
                            .ml(ui_px(-M.icon_size / 2.))
                            .size(ui_px(M.icon_size))
                            .rounded_full()
                            .bg(rgba(palette.foreground)),
                    ),
            )
            .when(self.enabled, |element| {
                element
                    .track_focus(&self.focus)
                    .tab_index(0)
                    .cursor(CursorStyle::PointingHand)
                    .focus_visible(move |style| style.border_color(rgba(palette.foreground)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|view, event: &gpui::MouseDownEvent, window, cx| {
                            window.focus(&view.focus, cx);
                            view.dragging = true;
                            view.drag_to(event.position.x, window, cx);
                        }),
                    )
                    .on_mouse_move(
                        cx.listener(|view, event: &gpui::MouseMoveEvent, window, cx| {
                            if view.dragging && event.pressed_button == Some(MouseButton::Left) {
                                view.drag_to(event.position.x, window, cx);
                            }
                        }),
                    )
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|view, event: &gpui::MouseUpEvent, _, cx| {
                            view.release(event.position.x, cx)
                        }),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|view, event: &gpui::MouseUpEvent, _, cx| {
                            view.release(event.position.x, cx)
                        }),
                    )
                    .on_key_down(cx.listener(|view, event: &gpui::KeyDownEvent, _, cx| {
                        let value = match event.keystroke.key.as_str() {
                            "left" | "down" => view.value.saturating_sub(1),
                            "right" | "up" => view.value.saturating_add(1),
                            "pageup" => view.value.saturating_add(1000),
                            "pagedown" => view.value.saturating_sub(1000),
                            "home" => 0,
                            "end" => view.maximum,
                            _ => return,
                        };
                        view.edit(value, PositionSettle::Immediate, cx);
                        cx.stop_propagation();
                    }))
                    .on_a11y_action(gpui::AccessibleAction::Increment, {
                        let view = cx.weak_entity();
                        move |_, _, cx| {
                            let _ = view.update(cx, |view, cx| {
                                view.edit(
                                    view.value.saturating_add(1),
                                    PositionSettle::Immediate,
                                    cx,
                                );
                            });
                        }
                    })
                    .on_a11y_action(gpui::AccessibleAction::Decrement, {
                        let view = cx.weak_entity();
                        move |_, _, cx| {
                            let _ = view.update(cx, |view, cx| {
                                view.edit(
                                    view.value.saturating_sub(1),
                                    PositionSettle::Immediate,
                                    cx,
                                );
                            });
                        }
                    })
            })
    }
}

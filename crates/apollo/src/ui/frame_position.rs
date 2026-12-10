//! GPUI position scrubber. The draft remains authoritative; this view owns only pointer/focus state.
use std::{cell::Cell, rc::Rc};

use gpui::{
    Bounds, Context, CursorStyle, EventEmitter, FocusHandle, MouseButton, Pixels, Role,
    Subscription, Window, div, prelude::*, rgba,
};

use super::{
    design::{METRICS as M, Palette, radius_px, ui_px},
    motion::PointerDrag,
    slider::slider_track,
};
use ::media::frame_capture::model::FrameTimestamp;
use app_core::app::frame_capture::PositionSettle;

pub(super) struct Scrubbed(pub i64, pub PositionSettle);

pub(super) struct Scrubber {
    focus: FocusHandle,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    value: i64,
    maximum: i64,
    enabled: bool,
    drag: PointerDrag,
    _blur_subscription: Subscription,
    palette: Palette,
}
impl EventEmitter<Scrubbed> for Scrubber {}

impl Scrubber {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle().tab_stop(true).tab_index(0);
        let subscription = cx.on_blur(&focus, window, |view, _, cx| {
            view.finish_drag(None, cx);
        });
        Self {
            focus,
            bounds: Rc::new(Cell::new(None)),
            value: 0,
            maximum: 0,
            enabled: false,
            drag: PointerDrag::default(),
            _blur_subscription: subscription,
            palette: Palette::DARK,
        }
    }
    pub(super) fn sync(&mut self, value: i64, maximum: i64, enabled: bool, palette: Palette) {
        self.maximum = maximum.max(0);
        self.value = value.clamp(0, self.maximum);
        self.enabled = enabled && maximum > 0;
        self.palette = palette;
        if !self.enabled {
            self.drag.cancel();
        }
    }
    fn pointer_fraction(&self, x: Pixels) -> Option<f32> {
        let bounds = self.bounds.get()?;
        let width = f32::from(bounds.size.width);
        if width <= 0. {
            return None;
        }
        Some((f32::from(x - bounds.origin.x) / width).clamp(0., 1.))
    }
    fn value_at(&self, fraction: f32) -> i64 {
        (f64::from(fraction) * self.maximum as f64).round() as i64
    }
    fn edit(&mut self, value: i64, settle: PositionSettle, cx: &mut Context<Self>) {
        if !self.enabled {
            return;
        }
        if settle == PositionSettle::Immediate {
            self.drag.cancel();
        }
        let value = value.clamp(0, self.maximum);
        if value != self.value || settle == PositionSettle::Immediate {
            self.value = value;
            cx.emit(Scrubbed(value, settle));
            cx.notify();
        }
    }
    fn drag_to(&mut self, x: Pixels, window: &mut Window, cx: &mut Context<Self>) {
        let Some(fraction) = self.pointer_fraction(x) else {
            return;
        };
        if self.drag.fraction() == Some(fraction) {
            return;
        }
        // Invalidate once per frame; subsequent samples replace the pending fraction.
        // The authoritative value event consumes that latest sample.
        let schedule = self.drag.move_to(fraction);
        if schedule {
            cx.notify();
            cx.on_next_frame(window, |view, _, cx| {
                let Some(fraction) = view.drag.take_frame() else {
                    return;
                };
                if view.drag.active() && view.enabled {
                    let value = view.value_at(fraction);
                    if value != view.value {
                        view.edit(value, PositionSettle::Debounced, cx);
                    }
                }
            });
        }
    }
    fn finish_drag(&mut self, x: Option<Pixels>, cx: &mut Context<Self>) {
        let fraction = x.and_then(|x| self.pointer_fraction(x));
        if let Some(fraction) = self.drag.finish(fraction) {
            self.edit(self.value_at(fraction), PositionSettle::Immediate, cx);
        }
    }
}

impl Render for Scrubber {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let committed_fraction = if self.maximum > 0 {
            (self.value as f64 / self.maximum as f64) as f32
        } else {
            0.
        };
        let fraction = self.drag.fraction().unwrap_or(committed_fraction);
        let bounds = self.bounds.clone();
        let view = cx.weak_entity();
        let active = self.drag.active_probe();
        div()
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
            .px(ui_px(M.icon_size / 2.))
            .rounded(radius_px())
            .border(ui_px(M.rule))
            .border_color(rgba(0))
            .child(slider_track(
                bounds,
                fraction,
                [palette.track(), palette.secondary(), palette.foreground],
                move |event, window, cx| {
                    if !active() {
                        return;
                    }
                    let Some(view) = view.upgrade() else {
                        return;
                    };
                    view.update(cx, |view, cx| {
                        if event.pressed_button == Some(MouseButton::Left) {
                            view.drag_to(event.position.x, window, cx);
                        } else {
                            view.finish_drag(None, cx);
                        }
                    });
                },
            ))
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
                            view.drag_to(event.position.x, window, cx);
                        }),
                    )
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|view, event: &gpui::MouseUpEvent, _, cx| {
                            view.finish_drag(Some(event.position.x), cx)
                        }),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|view, event: &gpui::MouseUpEvent, _, cx| {
                            view.finish_drag(Some(event.position.x), cx)
                        }),
                    )
                    .on_key_down(cx.listener(|view, event: &gpui::KeyDownEvent, _, cx| {
                        if event.keystroke.modifiers.modified() {
                            return;
                        }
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

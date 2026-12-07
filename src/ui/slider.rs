//! Reusable integer slider. The consuming view owns the preference and persistence.
use std::ops::RangeInclusive;

struct SliderRange {
    min: u8,
    max: u8,
}

impl SliderRange {
    fn new(range: RangeInclusive<u8>) -> Self {
        let (min, max) = range.into_inner();
        assert!(min < max, "slider requires an increasing range");
        Self { min, max }
    }

    fn clamp(&self, value: u8) -> u8 {
        value.clamp(self.min, self.max)
    }

    fn value_at(&self, fraction: f32) -> u8 {
        self.min + (fraction.clamp(0., 1.) * f32::from(self.max - self.min)).round() as u8
    }

    fn fraction_at(&self, value: u8) -> f32 {
        f32::from(self.clamp(value) - self.min) / f32::from(self.max - self.min)
    }
}

#[cfg(windows)]
mod view {
    use super::{RangeInclusive, SliderRange};
    use crate::ui::{
        design::{METRICS as M, Palette, radius_px, ui_px},
        motion::DragFrame,
    };
    use gpui::{
        Bounds, Context, CursorStyle, EventEmitter, FocusHandle, MouseButton, Pixels, Render, Role,
        Subscription, Window, div, prelude::*, relative, rgba,
    };
    use std::{cell::Cell, rc::Rc};

    pub(in crate::ui) struct SliderChanged {
        pub value: u8,
        pub settled: bool,
    }

    pub(in crate::ui) struct Slider {
        id: &'static str,
        label: &'static str,
        unit: &'static str,
        range: SliderRange,
        focus: FocusHandle,
        _blur_subscription: Subscription,
        bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
        value: u8,
        enabled: bool,
        dragging: bool,
        drag_fraction: Option<f32>,
        drag_frame: DragFrame<f32>,
        palette: Palette,
    }
    impl EventEmitter<SliderChanged> for Slider {}

    impl Slider {
        pub fn new(
            id: &'static str,
            label: &'static str,
            unit: &'static str,
            range: RangeInclusive<u8>,
            window: &mut Window,
            cx: &mut Context<Self>,
        ) -> Self {
            let range = SliderRange::new(range);
            let focus = cx.focus_handle().tab_stop(true).tab_index(0);
            let subscription = cx.on_blur(&focus, window, |slider, _, cx| {
                if slider.dragging {
                    let fraction = slider.drag_frame.cancel().or(slider.drag_fraction);
                    let value =
                        fraction.map_or(slider.value, |fraction| slider.range.value_at(fraction));
                    slider.edit(value, true, cx);
                }
            });
            Self {
                id,
                label,
                unit,
                value: range.max,
                range,
                focus,
                _blur_subscription: subscription,
                bounds: Rc::new(Cell::new(None)),
                enabled: true,
                dragging: false,
                drag_fraction: None,
                drag_frame: DragFrame::default(),
                palette: Palette::DARK,
            }
        }
        pub fn sync(&mut self, value: u8, enabled: bool, palette: Palette) {
            self.value = self.range.clamp(value);
            self.enabled = enabled;
            self.palette = palette;
            if !enabled {
                self.cancel_drag();
            }
        }
        pub fn cancel_drag(&mut self) {
            self.dragging = false;
            self.drag_fraction = None;
            let _ = self.drag_frame.cancel();
        }
        fn pointer_fraction(&self, x: Pixels) -> Option<f32> {
            let bounds = self.bounds.get()?;
            let width = f32::from(bounds.size.width);
            (width > 0.).then(|| (f32::from(x - bounds.origin.x) / width).clamp(0., 1.))
        }
        fn edit(&mut self, value: u8, settled: bool, cx: &mut Context<Self>) {
            if !self.enabled {
                return;
            }
            if settled {
                self.cancel_drag();
            }
            let value = self.range.clamp(value);
            if value != self.value || settled {
                self.value = value;
                cx.emit(SliderChanged { value, settled });
                cx.notify();
            }
        }
        fn drag_to(&mut self, x: Pixels, window: &mut Window, cx: &mut Context<Self>) {
            let Some(fraction) = self.pointer_fraction(x) else {
                return;
            };
            if self.drag_frame.push(fraction) {
                cx.on_next_frame(window, |view, _, cx| {
                    let Some(fraction) = view.drag_frame.take() else {
                        return;
                    };
                    if !view.enabled || !view.dragging {
                        return;
                    }
                    let previous = view.drag_fraction.replace(fraction);
                    let value = view.range.value_at(fraction);
                    if value == view.value {
                        // Paint sub-step pointer motion without notifying the root.
                        if previous != Some(fraction) {
                            cx.notify();
                        }
                    } else {
                        view.edit(value, false, cx);
                    }
                });
            }
        }
        fn release(&mut self, x: Pixels, cx: &mut Context<Self>) {
            if self.dragging {
                let fraction = self
                    .pointer_fraction(x)
                    .or(self.drag_frame.cancel())
                    .or(self.drag_fraction);
                let value = fraction.map_or(self.value, |fraction| self.range.value_at(fraction));
                self.edit(value, true, cx);
            }
        }
    }

    impl Render for Slider {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let palette = self.palette;
            let fraction = self
                .drag_fraction
                .unwrap_or_else(|| self.range.fraction_at(self.value));
            let bounds = self.bounds.clone();
            let ink = if self.enabled {
                palette.foreground
            } else {
                palette.disabled()
            };
            div()
                .on_children_prepainted(move |children, _, _| bounds.set(children.first().copied()))
                .id(self.id)
                .role(Role::Slider)
                .aria_label(self.label)
                .aria_value(format!("{}{}", self.value, self.unit))
                .aria_numeric_value(f64::from(self.value))
                .aria_min_numeric_value(f64::from(self.range.min))
                .aria_max_numeric_value(f64::from(self.range.max))
                .w_full()
                .min_w_0()
                .h(ui_px(M.compact_height))
                .flex()
                .items_center()
                // Keep the circular thumb within the hit area at both endpoints.
                .px(ui_px(M.icon_size / 2.))
                .rounded(radius_px())
                .border(ui_px(M.rule))
                .border_color(rgba(0))
                .child(
                    div()
                        .relative()
                        .w_full()
                        .h(ui_px(M.tight))
                        .rounded_full()
                        .bg(rgba(palette.track()))
                        .child(
                            div()
                                .h_full()
                                .w(relative(fraction))
                                .rounded_full()
                                .bg(rgba(ink)),
                        )
                        .child(
                            div()
                                .absolute()
                                .left(relative(fraction))
                                .top(ui_px((M.tight - M.icon_size) / 2.))
                                .ml(ui_px(-M.icon_size / 2.))
                                .size(ui_px(M.icon_size))
                                .rounded_full()
                                .bg(rgba(ink)),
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
                        .on_mouse_move(cx.listener(
                            |view, event: &gpui::MouseMoveEvent, window, cx| {
                                if view.dragging && event.pressed_button == Some(MouseButton::Left)
                                {
                                    view.drag_to(event.position.x, window, cx);
                                }
                            },
                        ))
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
                                "pagedown" => view.value.saturating_sub(5),
                                "pageup" => view.value.saturating_add(5),
                                "home" => view.range.min,
                                "end" => view.range.max,
                                _ => return,
                            };
                            view.edit(value, true, cx);
                            cx.stop_propagation();
                        }))
                        .on_a11y_action(gpui::AccessibleAction::Increment, {
                            let view = cx.weak_entity();
                            move |_, _, cx| {
                                let _ = view.update(cx, |view, cx| {
                                    view.edit(view.value.saturating_add(1), true, cx)
                                });
                            }
                        })
                        .on_a11y_action(gpui::AccessibleAction::Decrement, {
                            let view = cx.weak_entity();
                            move |_, _, cx| {
                                let _ = view.update(cx, |view, cx| {
                                    view.edit(view.value.saturating_sub(1), true, cx)
                                });
                            }
                        })
                })
        }
    }
}

#[cfg(windows)]
pub(super) use view::{Slider, SliderChanged};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn track_maps_to_configured_ranges_and_clamps_outside() {
        for (min, max) in [(60, 100), (0, 255), (12, 20)] {
            let range = SliderRange::new(min..=max);
            assert_eq!(range.value_at(-0.1), min);
            assert_eq!(range.value_at(0.), min);
            assert_eq!(range.value_at(1.), max);
            assert_eq!(range.value_at(1.1), max);
            for value in min..=max {
                assert_eq!(range.value_at(range.fraction_at(value)), value);
            }
            assert_eq!(range.fraction_at(0), 0.);
            assert_eq!(range.fraction_at(255), 1.);
        }
        assert_eq!(SliderRange::new(60..=100).value_at(0.5), 80);
    }
}

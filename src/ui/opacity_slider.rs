//! The opacity preference owns the value; this slider owns only interaction state.
use crate::settings::{MAX_WINDOW_OPACITY, MIN_WINDOW_OPACITY};

fn opacity_at(fraction: f32) -> u8 {
    MIN_WINDOW_OPACITY
        + (fraction.clamp(0., 1.) * f32::from(MAX_WINDOW_OPACITY - MIN_WINDOW_OPACITY)).round()
            as u8
}

#[cfg(windows)]
mod view {
    use super::{MAX_WINDOW_OPACITY, MIN_WINDOW_OPACITY, opacity_at};
    use crate::ui::design::{METRICS as M, Palette, radius_px, ui_px};
    use gpui::{
        Bounds, Context, CursorStyle, EventEmitter, FocusHandle, MouseButton, Pixels, Render, Role,
        Subscription, Window, div, prelude::*, relative, rgba,
    };
    use std::{cell::Cell, rc::Rc};

    pub(in crate::ui) struct OpacityChanged {
        pub value: u8,
        pub settled: bool,
    }

    pub(in crate::ui) struct OpacitySlider {
        focus: FocusHandle,
        _blur_subscription: Subscription,
        bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
        value: u8,
        enabled: bool,
        dragging: bool,
        palette: Palette,
    }
    impl EventEmitter<OpacityChanged> for OpacitySlider {}

    impl OpacitySlider {
        pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
            let focus = cx.focus_handle().tab_stop(true).tab_index(0);
            let subscription = cx.on_blur(&focus, window, |slider, _, cx| {
                if slider.dragging {
                    slider.cancel_drag();
                    slider.edit(slider.value, true, cx);
                }
            });
            Self {
                focus,
                _blur_subscription: subscription,
                bounds: Rc::new(Cell::new(None)),
                value: MAX_WINDOW_OPACITY,
                enabled: true,
                dragging: false,
                palette: Palette::DARK,
            }
        }
        pub fn sync(&mut self, value: u8, enabled: bool, palette: Palette) {
            self.value = value.clamp(MIN_WINDOW_OPACITY, MAX_WINDOW_OPACITY);
            self.enabled = enabled;
            self.palette = palette;
            if !enabled {
                self.cancel_drag();
            }
        }
        pub fn cancel_drag(&mut self) {
            self.dragging = false;
        }
        fn pointer_value(&self, x: Pixels) -> Option<u8> {
            let bounds = self.bounds.get()?;
            let width = f32::from(bounds.size.width);
            (width > 0.).then(|| opacity_at(f32::from(x - bounds.origin.x) / width))
        }
        fn edit(&mut self, value: u8, settled: bool, cx: &mut Context<Self>) {
            if !self.enabled {
                return;
            }
            let value = value.clamp(MIN_WINDOW_OPACITY, MAX_WINDOW_OPACITY);
            if value != self.value || settled {
                self.value = value;
                cx.emit(OpacityChanged { value, settled });
                cx.notify();
            }
        }
        fn release(&mut self, x: Pixels, cx: &mut Context<Self>) {
            if self.dragging {
                self.dragging = false;
                self.edit(self.pointer_value(x).unwrap_or(self.value), true, cx);
            }
        }
    }

    impl Render for OpacitySlider {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let palette = self.palette;
            let fraction = f32::from(self.value - MIN_WINDOW_OPACITY)
                / f32::from(MAX_WINDOW_OPACITY - MIN_WINDOW_OPACITY);
            let bounds = self.bounds.clone();
            let ink = if self.enabled {
                palette.foreground
            } else {
                palette.disabled()
            };
            div()
                .on_children_prepainted(move |children, _, _| bounds.set(children.first().copied()))
                .id("window-opacity-slider")
                .role(Role::Slider)
                .aria_label("Window opacity")
                .aria_value(format!("{}%", self.value))
                .aria_numeric_value(f64::from(self.value))
                .aria_min_numeric_value(f64::from(MIN_WINDOW_OPACITY))
                .aria_max_numeric_value(f64::from(MAX_WINDOW_OPACITY))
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
                        .bg(rgba(palette.separator()))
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
                                if let Some(value) = view.pointer_value(event.position.x) {
                                    view.edit(value, false, cx);
                                }
                            }),
                        )
                        .on_mouse_move(cx.listener(|view, event: &gpui::MouseMoveEvent, _, cx| {
                            if view.dragging
                                && event.pressed_button == Some(MouseButton::Left)
                                && let Some(value) = view.pointer_value(event.position.x)
                            {
                                view.edit(value, false, cx);
                            }
                        }))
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
                                "home" => MIN_WINDOW_OPACITY,
                                "end" => MAX_WINDOW_OPACITY,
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
pub(super) use view::{OpacityChanged, OpacitySlider};

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn track_maps_to_the_supported_range_and_clamps_outside() {
        assert_eq!(opacity_at(-0.1), MIN_WINDOW_OPACITY);
        assert_eq!(opacity_at(0.), MIN_WINDOW_OPACITY);
        assert_eq!(opacity_at(0.5), 80);
        assert_eq!(opacity_at(1.), MAX_WINDOW_OPACITY);
        assert_eq!(opacity_at(1.1), MAX_WINDOW_OPACITY);
        for value in MIN_WINDOW_OPACITY..=MAX_WINDOW_OPACITY {
            let fraction = f32::from(value - MIN_WINDOW_OPACITY)
                / f32::from(MAX_WINDOW_OPACITY - MIN_WINDOW_OPACITY);
            assert_eq!(opacity_at(fraction), value);
        }
    }
}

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
        motion::{PointerDrag, detail_spring},
    };
    use gpui::{
        AnimationExt, App, Bounds, Context, Corners, CursorStyle, DispatchPhase, EventEmitter,
        FocusHandle, MouseButton, MouseMoveEvent, Pixels, Render, Role, Subscription, Window,
        canvas, div, fill, point, prelude::*, rgba, size,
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
        drag: PointerDrag,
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
                slider.finish_drag(None, cx);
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
                drag: PointerDrag::default(),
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
            self.drag.cancel();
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
                    if !view.enabled || !view.drag.active() {
                        return;
                    }
                    let value = view.range.value_at(fraction);
                    if value != view.value {
                        view.edit(value, false, cx);
                    }
                });
            }
        }
        fn finish_drag(&mut self, x: Option<Pixels>, cx: &mut Context<Self>) {
            let fraction = x.and_then(|x| self.pointer_fraction(x));
            if let Some(fraction) = self.drag.finish(fraction) {
                self.edit(self.range.value_at(fraction), true, cx);
            }
        }
    }

    /// Paint the moving fill and thumb inside one measured layout element.
    /// Listen during window capture so a drag keeps tracking outside the track
    /// without starting a GPUI drag-and-drop preview (which refreshes the window).
    pub(in crate::ui) fn slider_track(
        measured: Rc<Cell<Option<Bounds<Pixels>>>>,
        fraction: f32,
        colors: [u32; 3],
        on_move: impl Fn(&MouseMoveEvent, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        let diameter = ui_px(M.icon_size);
        canvas(
            move |bounds, _, _| measured.set(Some(bounds)),
            move |bounds, (), window, _| {
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        on_move(event, window, cx);
                    }
                });
                if bounds.size.width <= gpui::px(0.) {
                    return;
                }
                let radius = bounds.size.height / 2.;
                let width = bounds.size.width * fraction.clamp(0., 1.);
                window.paint_quad(fill(bounds, rgba(colors[0])).corner_radii(Corners::all(radius)));
                if width > gpui::px(0.) {
                    let filled = Bounds::new(bounds.origin, size(width, bounds.size.height));
                    window.paint_quad(
                        fill(filled, rgba(colors[1]))
                            .corner_radii(Corners::all(radius.min(width / 2.))),
                    );
                }
                let center = point(bounds.origin.x + width, bounds.center().y);
                let thumb = Bounds::centered_at(center, size(diameter, diameter));
                window.paint_quad(
                    fill(thumb, rgba(colors[2])).corner_radii(Corners::all(diameter / 2.)),
                );
            },
        )
        .w_full()
        .h(ui_px(M.tight))
    }

    impl Render for Slider {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let palette = self.palette;
            let fraction = self
                .drag
                .fraction()
                .unwrap_or_else(|| self.range.fraction_at(self.value));
            let bounds = self.bounds.clone();
            let view = cx.weak_entity();
            let active = self.drag.active_probe();
            // Direct manipulation must track the pointer, not chase it. Ease only
            // non-drag value changes and the small final quantization correction.
            let spring = detail_spring(fraction, self.drag.active() || !self.enabled, 0.001);
            let ink = if self.enabled {
                palette.foreground
            } else {
                palette.disabled()
            };
            div()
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
                .child(div().w_full().with_spring(
                    "slider-position",
                    spring,
                    move |element, progress| {
                        element.child(slider_track(
                            bounds,
                            progress,
                            [palette.track(), ink, ink],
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
pub(super) use view::{Slider, SliderChanged, slider_track};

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

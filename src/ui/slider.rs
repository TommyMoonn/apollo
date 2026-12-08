//! Reusable integer slider. The consuming view owns the preference and persistence.
use super::number::NumberSpec;

struct SliderRange {
    min: u8,
    max: u8,
    step: u8,
}

impl SliderRange {
    fn new(spec: NumberSpec) -> Self {
        let min = u8::try_from(spec.minimum).expect("slider minimum fits u8");
        let max = u8::try_from(spec.maximum).expect("slider maximum fits u8");
        let step = u8::try_from(spec.step).expect("slider step fits u8");
        assert!(spec.whole_units && min < max && step > 0);
        assert!(min.is_multiple_of(step) && max.is_multiple_of(step));
        Self { min, max, step }
    }

    fn clamp(&self, value: u8) -> u8 {
        self.value_at(
            f32::from(value.clamp(self.min, self.max) - self.min) / f32::from(self.max - self.min),
        )
    }

    fn value_at(&self, fraction: f32) -> u8 {
        let steps = (self.max - self.min) / self.step;
        self.min + (fraction.clamp(0., 1.) * f32::from(steps)).round() as u8 * self.step
    }

    fn fraction_at(&self, value: u8) -> f32 {
        f32::from(self.clamp(value) - self.min) / f32::from(self.max - self.min)
    }

    fn offset(&self, value: u8, steps: i16) -> u8 {
        self.clamp(
            (i16::from(value) + steps * i16::from(self.step))
                .clamp(i16::from(self.min), i16::from(self.max)) as u8,
        )
    }
}

#[cfg(windows)]
mod view {
    use super::{NumberSpec, SliderRange};
    use crate::ui::{
        components,
        design::{METRICS as M, Palette, TextRole, radius_px, ui_px},
        motion::{PointerDrag, detail_spring},
        text_input::{Changed, TextInput},
    };
    use gpui::{
        AnimationExt, App, Bounds, Context, Corners, CursorStyle, DispatchPhase, Entity,
        EventEmitter, FocusHandle, MouseButton, MouseMoveEvent, Pixels, Render, Role, Subscription,
        Window, canvas, div, fill, point, prelude::*, rgba, size,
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
        input: Entity<TextInput>,
        _input_subscription: Subscription,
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
            spec: NumberSpec,
            value: u8,
            window: &mut Window,
            cx: &mut Context<Self>,
        ) -> Self {
            let range = SliderRange::new(spec);
            let value = range.clamp(value);
            let input = cx.new(|cx| {
                TextInput::new_committed_number(
                    i16::from(value),
                    format!("{label} value"),
                    spec,
                    window,
                    cx,
                )
            });
            let input_subscription =
                cx.subscribe_in(&input, window, |slider, _, changed: &Changed, _, cx| {
                    // A track press supersedes a draft committed by the editor's blur.
                    if !slider.drag.active()
                        && let Ok(value) = changed.0.parse::<u8>()
                    {
                        slider.edit(value, true, cx);
                    }
                });
            let focus = cx.focus_handle().tab_stop(true).tab_index(0);
            let subscription = cx.on_blur(&focus, window, |slider, _, cx| {
                slider.finish_drag(None, cx);
            });
            Self {
                id,
                label,
                unit: spec.unit,
                value,
                range,
                focus,
                _blur_subscription: subscription,
                input,
                _input_subscription: input_subscription,
                bounds: Rc::new(Cell::new(None)),
                enabled: true,
                drag: PointerDrag::default(),
                palette: Palette::DARK,
            }
        }
        pub fn sync(&mut self, value: u8, enabled: bool, palette: Palette) {
            self.enabled = enabled;
            self.palette = palette;
            if !enabled {
                self.cancel_drag();
            }
            // Typography and zoom commit only on release, so a parent redraw
            // must not overwrite their in-progress track value.
            if !self.drag.active() {
                self.value = self.range.clamp(value);
            }
        }
        pub fn editor_focus(&self, cx: &App) -> FocusHandle {
            self.input.read(cx).focus_handle()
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
            self.value = value;
            cx.emit(SliderChanged { value, settled });
            cx.notify();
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
            let started = !self.drag.active();
            let schedule = self.drag.move_to(fraction);
            if started {
                // A deliberate track press is an edit even at the current value.
                self.edit(self.range.value_at(fraction), false, cx);
            }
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

    const TRACK_WIDTH: f32 = 148.;

    // All appearance sliders reserve the same track, three-digit editor and
    // unit slot at the effective font size. Unit changes cannot move the track.
    fn editor_width(window: &Window) -> Pixels {
        ui_px(52.).max(
            components::text_width(window.text_system(), TextRole::Control, "150")
                + ui_px(2. * (M.compact + M.rule) + 2.),
        )
    }

    fn unit_width(window: &Window) -> Pixels {
        components::text_width(window.text_system(), TextRole::Control, "px").max(
            components::text_width(window.text_system(), TextRole::Control, "%"),
        )
    }

    pub(in crate::ui) fn control_width(window: &Window) -> Pixels {
        ui_px(TRACK_WIDTH + M.related + M.tight) + editor_width(window) + unit_width(window)
    }

    impl Render for Slider {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
            self.input.update(cx, |input, _| {
                input.sync_number(i16::from(self.value), self.enabled, palette, window);
            });
            let track = div()
                .id(self.id)
                .role(Role::Slider)
                .aria_label(self.label)
                .aria_value(format!("{}{}", self.value, self.unit))
                .aria_numeric_value(f64::from(self.value))
                .aria_min_numeric_value(f64::from(self.range.min))
                .aria_max_numeric_value(f64::from(self.range.max))
                .w_full()
                .min_w_0()
                .h(components::control_height())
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
                            if event.keystroke.modifiers.modified() {
                                return;
                            }
                            let value = match event.keystroke.key.as_str() {
                                "left" | "down" => view.range.offset(view.value, -1),
                                "right" | "up" => view.range.offset(view.value, 1),
                                "pagedown" => view.range.offset(view.value, -5),
                                "pageup" => view.range.offset(view.value, 5),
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
                                    view.edit(view.range.offset(view.value, 1), true, cx)
                                });
                            }
                        })
                        .on_a11y_action(gpui::AccessibleAction::Decrement, {
                            let view = cx.weak_entity();
                            move |_, _, cx| {
                                let _ = view.update(cx, |view, cx| {
                                    view.edit(view.range.offset(view.value, -1), true, cx)
                                });
                            }
                        })
                });
            div()
                .flex()
                .items_center()
                .gap(ui_px(M.related))
                .w(control_width(window))
                .max_w_full()
                .min_w_0()
                .child(div().flex_1().min_w_0().child(track))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .flex_shrink_0()
                        .gap(ui_px(M.tight))
                        .child(div().w(editor_width(window)).child(self.input.clone()))
                        .child(
                            TextRole::Control
                                .apply(div())
                                .w(unit_width(window))
                                .relative()
                                .top(components::control_text_offset(window))
                                .text_color(rgba(palette.secondary()))
                                .child(self.unit),
                        ),
                )
        }
    }
}

#[cfg(windows)]
pub(super) use view::{Slider, SliderChanged, control_width, slider_track};

#[cfg(test)]
mod tests {
    use super::*;

    use crate::ui::number::{
        CONTRAST_SPEC, CORNER_RADIUS_SPEC, FONT_SIZE_SPEC, UI_ZOOM_SPEC, WINDOW_OPACITY_SPEC,
    };

    #[test]
    fn slider_and_numeric_entry_agree_on_supported_values() {
        for spec in [
            FONT_SIZE_SPEC,
            UI_ZOOM_SPEC,
            CORNER_RADIUS_SPEC,
            WINDOW_OPACITY_SPEC,
            CONTRAST_SPEC,
        ] {
            let range = SliderRange::new(spec);
            assert_eq!(range.value_at(-0.1), range.min);
            assert_eq!(range.value_at(1.1), range.max);
            for value in 0..=255 {
                let expected = spec.parse_committed(&value.to_string()).unwrap() as u8;
                assert_eq!(range.clamp(value), expected);
                assert_eq!(range.value_at(range.fraction_at(value)), expected);
            }
        }
    }

    #[test]
    fn stepped_slider_drag_and_keyboard_reach_only_valid_zoom_values() {
        let range = SliderRange::new(UI_ZOOM_SPEC);
        for i in 0..=1000 {
            let value = range.value_at(i as f32 / 1000.);
            assert!(UI_ZOOM_SPEC.parse(&value.to_string()).is_some());
        }
        assert_eq!(range.value_at(0.5), 115);
        assert_eq!(range.offset(100, 1), 105);
        assert_eq!(range.offset(100, -1), 95);
        assert_eq!(range.offset(140, 5), 150);
        assert_eq!(range.offset(90, -5), 80);
    }
}

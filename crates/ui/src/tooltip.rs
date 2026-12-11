//! Shared tooltip timing and native presentation.
use std::time::{Duration, Instant};

const SHOW_DELAY: Duration = Duration::from_millis(500);
const HANDOFF_GRACE: Duration = Duration::from_millis(300);

/// Warm while a tooltip is displayed, and briefly after its dismissal so the
/// pointer can cross the space between adjacent controls. Pending hovers do not
/// participate. Multiple native views may briefly overlap during a handoff.
#[derive(Default)]
struct TooltipTiming {
    visible: usize,
    hidden_at: Option<Instant>,
}

impl TooltipTiming {
    fn reveal_delay(&self, now: Instant) -> Duration {
        if self.visible > 0
            || self
                .hidden_at
                .is_some_and(|hidden| now.saturating_duration_since(hidden) < HANDOFF_GRACE)
        {
            Duration::ZERO
        } else {
            SHOW_DELAY
        }
    }

    fn show(&mut self) {
        self.visible += 1;
        self.hidden_at = None;
    }

    fn hide(&mut self, now: Instant) {
        self.visible -= 1;
        if self.visible == 0 {
            self.hidden_at = Some(now);
        }
    }
}

#[cfg(windows)]
mod native {
    use super::TooltipTiming;
    use crate::design::{METRICS as M, Palette, TextRole, effective_motion, radius_px, ui_px};
    use gpui::{
        Anchor, Animation, AnimationExt, BackgroundExecutor, Bounds, Context, Div, ElementId,
        Pixels, Stateful, Task, Window, anchored, canvas, div, prelude::*, px, rgba,
    };
    use std::{
        cell::{Cell, RefCell},
        rc::{Rc, Weak},
        time::Duration,
    };

    // GPUI owns hover tracking, dismissal and overlay selection. Its tooltip API
    // places views at the pointer, so measure the trigger's window-space anchor.
    struct TooltipContent {
        bounds: Option<Bounds<Pixels>>,
        text: String,
        palette: Palette,
    }

    type TooltipState = Rc<RefCell<TooltipContent>>;

    thread_local! {
        static HELP_TOOLTIPS: Cell<app_core::settings::HelpTooltips> = const { Cell::new(app_core::settings::HelpTooltips::Default) };
    }

    pub fn apply_help_tooltips(preference: app_core::settings::HelpTooltips) {
        HELP_TOOLTIPS.set(preference);
    }

    /// Opt in only for nonessential help. The ordinary tooltip path is unaffected
    /// so errors, full paths, truncated text and icon-only action names remain available.
    pub fn with_help_tooltip(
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

    pub fn with_tooltip(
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
                            let state =
                                window.with_global_id("tooltip-anchor".into(), |id, window| {
                                    window.with_element_state(
                                        id,
                                        |state: Option<TooltipState>, _| {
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
                                        },
                                    )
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
            // The native delay is fixed when the trigger is rendered. Decide the
            // actual reveal delay at hover time instead, so cached controls cannot
            // retain a stale warm/cold delay. GPUI still owns hover cancellation.
            .tooltip_show_delay(Duration::ZERO)
            .tooltip(move |_, cx| {
                let content = Rc::clone(&current.borrow());
                cx.new(|cx| Tooltip::new(content, cx)).into()
            })
    }

    #[derive(Default)]
    struct TooltipSession(Rc<RefCell<TooltipTiming>>);

    impl gpui::Global for TooltipSession {}

    struct Tooltip {
        content: TooltipState,
        session: Rc<RefCell<TooltipTiming>>,
        cycle: Weak<HoverCycle>,
        generation: usize,
    }

    impl Tooltip {
        fn new(content: TooltipState, cx: &mut Context<Self>) -> Self {
            Self {
                content,
                session: Rc::clone(&cx.default_global::<TooltipSession>().0),
                cycle: Weak::new(),
                generation: 0,
            }
        }
    }

    // GPUI may retain a tooltip request after it stops painting that view.
    // The painted element owns this cycle; the view keeps only a weak handle.
    // Leaving cancels the dwell timer and starts the grace period if shown.
    struct HoverCycle {
        session: Rc<RefCell<TooltipTiming>>,
        clock: BackgroundExecutor,
        ready: Rc<Cell<bool>>,
        _reveal: Option<Task<()>>,
        shown: Cell<bool>,
        animate: Cell<bool>,
    }

    impl HoverCycle {
        fn new(session: Rc<RefCell<TooltipTiming>>, window: &Window, cx: &gpui::App) -> Self {
            let clock = cx.background_executor().clone();
            let delay = if window.last_input_was_touch() {
                Duration::ZERO
            } else {
                session.borrow().reveal_delay(clock.now())
            };
            let immediate = delay.is_zero();
            let ready = Rc::new(Cell::new(immediate));
            let reveal = (!immediate).then(|| {
                let ready = Rc::clone(&ready);
                let timer = clock.timer(delay);
                window.spawn(cx, async move |cx| {
                    timer.await;
                    ready.set(true);
                    let _ = cx.update(|window, _| window.refresh());
                })
            });
            Self {
                session,
                clock,
                ready,
                _reveal: reveal,
                shown: Cell::new(false),
                animate: Cell::new(!immediate),
            }
        }

        fn mark_shown(&self) {
            if !self.shown.replace(true) {
                self.session.borrow_mut().show();
            }
        }
    }

    impl Drop for HoverCycle {
        fn drop(&mut self) {
            if self.shown.get() {
                self.session.borrow_mut().hide(self.clock.now());
            }
        }
    }

    impl gpui::Render for Tooltip {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let cycle = self.cycle.upgrade().unwrap_or_else(|| {
                let cycle = Rc::new(HoverCycle::new(Rc::clone(&self.session), window, cx));
                self.cycle = Rc::downgrade(&cycle);
                self.generation = self.generation.wrapping_add(1);
                cycle
            });
            let ready = cycle.ready.get();
            let animate = cycle.animate.get();
            let id = ElementId::View(cx.entity_id());
            let marker = canvas(|_, _, _| {}, {
                let cycle = Rc::clone(&cycle);
                move |_, (), window, _| {
                    if ready {
                        cycle.mark_shown();
                    }
                    window.with_global_id(id, |id, window| {
                        window.with_element_state(id, |_: Option<Rc<HoverCycle>>, _| ((), cycle));
                    });
                }
            })
            .size(px(0.));
            if !ready {
                // No painted content or hit area until the dwell completes.
                return marker.into_any_element();
            }
            let content = self.content.borrow();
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
            let surface = div().p(gutter).child(surface).child(marker.absolute());
            // Only the cold entrance animates; warm handoffs and reduced motion
            // paint at full opacity immediately. No geometry changes during motion.
            let duration = effective_motion().tooltip_ms;
            let surface = if animate && duration != 0 {
                surface
                    .with_animation(
                        ("tooltip-entry", self.generation),
                        Animation::new(Duration::from_millis(duration))
                            .with_easing(gpui::ease_out_quint()),
                        |surface, progress| surface.opacity(progress),
                    )
                    .into_any_element()
            } else {
                cycle.animate.set(false);
                surface.into_any_element()
            };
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
}

#[cfg(windows)]
pub use native::{apply_help_tooltips, with_help_tooltip, with_tooltip};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unshown_hovers_never_warm_the_next_trigger() {
        let timing = TooltipTiming::default();
        let start = Instant::now();
        assert_eq!(timing.reveal_delay(start), SHOW_DELAY);
        // Hovering and leaving before reveal does not register a shown tooltip.
        assert_eq!(
            timing.reveal_delay(start + Duration::from_secs(1)),
            SHOW_DELAY
        );
    }

    #[test]
    fn visible_tooltips_and_brief_handoffs_skip_the_delay() {
        let mut timing = TooltipTiming::default();
        let start = Instant::now();
        timing.show();
        let leave = start + Duration::from_secs(60);
        assert_eq!(timing.reveal_delay(leave), Duration::ZERO);
        timing.hide(leave);
        assert_eq!(
            timing.reveal_delay(leave + HANDOFF_GRACE - Duration::from_millis(1)),
            Duration::ZERO
        );
        assert_eq!(timing.reveal_delay(leave + HANDOFF_GRACE), SHOW_DELAY);
    }

    #[test]
    fn retiring_the_previous_view_does_not_cool_an_active_handoff() {
        let mut timing = TooltipTiming::default();
        let start = Instant::now();
        timing.show();
        timing.show();
        timing.hide(start);
        let leave = start + Duration::from_secs(2);
        assert_eq!(timing.reveal_delay(leave), Duration::ZERO);
        timing.hide(leave);
        assert_eq!(timing.reveal_delay(leave), Duration::ZERO);
        assert_eq!(timing.reveal_delay(leave + HANDOFF_GRACE), SHOW_DELAY);
    }
}

//! Frame-clocked presentation motion. Input values and scroll destinations are
//! authoritative; interpolation never changes a persisted value or worker deadline.
use std::{cell::Cell, rc::Rc, time::Duration};

const REST: f32 = 0.5;

#[derive(Default)]
struct Glide {
    shown: f32,
    target: f32,
}

impl Glide {
    fn jump(&mut self, position: f32) {
        self.shown = position;
        self.target = position;
    }

    fn aim(&mut self, position: f32, reach: f32) {
        self.target = position.clamp(-reach.max(0.), 0.);
    }

    fn running(&self) -> bool {
        self.shown != self.target
    }

    fn advance(&mut self, elapsed: Duration, duration_ms: u64, reach: f32) -> f32 {
        self.aim(self.target, reach);
        self.shown = self.shown.clamp(-reach.max(0.), 0.);
        let remaining = self.target - self.shown;
        if duration_ms == 0 || remaining.abs() <= REST {
            self.shown = self.target;
        } else {
            // Time-based exponential convergence, not a fixed amount per frame.
            // Bound a stalled frame so resuming a busy window does not teleport.
            let elapsed_ms = elapsed.min(Duration::from_millis(64)).as_secs_f32() * 1000.;
            let ease = 1. - (-4.6 * elapsed_ms / duration_ms as f32).exp();
            self.shown += remaining * ease;
            if (self.target - self.shown).abs() <= REST || self.shown == self.target {
                self.shown = self.target;
            }
        }
        self.shown
    }
}

/// Latest pointer sample wins; one outstanding frame can service any number
/// of moves. Cancelling clears the sample without arming another callback.
struct DragFrame<T> {
    pending: Option<T>,
    armed: bool,
}

impl<T> Default for DragFrame<T> {
    fn default() -> Self {
        Self {
            pending: None,
            armed: false,
        }
    }
}

impl<T> DragFrame<T> {
    pub fn push(&mut self, value: T) -> bool {
        self.pending = Some(value);
        !std::mem::replace(&mut self.armed, true)
    }

    pub fn take(&mut self) -> Option<T> {
        self.armed = false;
        self.pending.take()
    }

    pub fn cancel(&mut self) -> Option<T> {
        self.pending.take()
    }
}

/// Continuous pointer presentation, independent of the owner's discrete value.
/// A release always uses the latest pointer, even when a frame is still pending.
#[derive(Default)]
pub struct PointerDrag {
    fraction: Rc<Cell<Option<f32>>>,
    frame: DragFrame<f32>,
}

impl PointerDrag {
    pub fn active(&self) -> bool {
        self.fraction.get().is_some()
    }

    pub fn fraction(&self) -> Option<f32> {
        self.fraction.get()
    }

    /// Capture listeners run for window-wide pointer moves. Inspect this cheap
    /// shared flag before touching GPUI's entity map, even while idle.
    pub fn active_probe(&self) -> impl Fn() -> bool + 'static {
        let fraction = Rc::clone(&self.fraction);
        move || fraction.get().is_some()
    }

    pub fn move_to(&mut self, fraction: f32) -> bool {
        let fraction = fraction.clamp(0., 1.);
        if self.fraction.get() == Some(fraction) {
            return false;
        }
        self.fraction.set(Some(fraction));
        self.frame.push(fraction)
    }

    pub fn take_frame(&mut self) -> Option<f32> {
        self.frame.take()
    }

    pub fn finish(&mut self, release: Option<f32>) -> Option<f32> {
        let previous = self.fraction.take()?;
        let _ = self.frame.cancel();
        Some(release.unwrap_or(previous).clamp(0., 1.))
    }

    pub fn cancel(&mut self) {
        self.fraction.set(None);
        let _ = self.frame.cancel();
    }
}

#[cfg(windows)]
mod native {
    use super::Glide;
    use crate::design::effective_motion;
    use gpui::{
        App, Div, EntityId, Pixels, Point, ScrollEvent, ScrollHandle, SpringAnimation,
        SpringConfig, SpringPlayback, Stateful, Window, prelude::*, px,
    };
    use std::{
        cell::RefCell,
        rc::{Rc, Weak},
        time::Instant,
    };

    /// Shared critically damped spring for small presentation details. The
    /// target is never delayed; direct manipulation can bypass interpolation.
    pub(crate) fn detail_spring(
        target: f32,
        immediate: bool,
        epsilon: f32,
    ) -> SpringAnimation<f32> {
        let duration = effective_motion().detail_ms;
        let frequency = 6. / (duration.max(1) as f32 / 1000.);
        SpringAnimation::new(SpringConfig::new(frequency * frequency, 2. * frequency, 1.))
            .to(target)
            .with_epsilon(epsilon)
            .playback(if immediate || duration == 0 {
                SpringPlayback::Completed
            } else {
                SpringPlayback::Running
            })
    }

    #[derive(Clone, Copy)]
    enum Axis {
        Horizontal,
        Vertical,
    }

    impl Axis {
        fn get(self, point: Point<Pixels>) -> f32 {
            f32::from(match self {
                Self::Horizontal => point.x,
                Self::Vertical => point.y,
            })
        }

        fn put(self, mut point: Point<Pixels>, value: f32) -> Point<Pixels> {
            match self {
                Self::Horizontal => point.x = px(value),
                Self::Vertical => point.y = px(value),
            }
            point
        }
    }

    #[derive(Default)]
    struct State {
        glide: Glide,
        armed: bool,
        beat: Option<Instant>,
    }

    /// ScrollHandle is still GPUI's source of layout bounds and hit testing.
    /// Only discrete wheel steps and arrow navigation are animated. Precise
    /// trackpad input retains its native position and momentum.
    #[derive(Clone)]
    pub struct SmoothScroll(Rc<ScrollSurface>);

    struct ScrollSurface {
        handle: ScrollHandle,
        state: RefCell<State>,
        axis: Axis,
        owner: EntityId,
    }

    impl SmoothScroll {
        fn new(axis: Axis, owner: EntityId) -> Self {
            Self(Rc::new(ScrollSurface {
                handle: ScrollHandle::new(),
                state: RefCell::default(),
                axis,
                owner,
            }))
        }

        pub fn horizontal(owner: EntityId) -> Self {
            Self::new(Axis::Horizontal, owner)
        }

        pub fn vertical(owner: EntityId) -> Self {
            Self::new(Axis::Vertical, owner)
        }

        pub fn handle(&self) -> &ScrollHandle {
            &self.0.handle
        }

        fn reach(&self) -> f32 {
            self.0.axis.get(self.0.handle.max_offset()).max(0.)
        }

        fn position(&self) -> f32 {
            self.0.axis.get(self.0.handle.offset())
        }

        fn place(&self, position: f32) {
            self.0
                .handle
                .set_offset(self.0.axis.put(self.0.handle.offset(), position));
        }

        /// Reconcile focus scrolling, resizing, or another native placement
        /// after layout has clamped the handle. Never pull it back to an old target.
        pub fn sync(&self) {
            let position = self.position();
            let mut state = self.0.state.borrow_mut();
            if state.glide.shown != position {
                state.glide.jump(position);
                state.beat = None;
            }
        }

        pub fn stop(&self) {
            let mut state = self.0.state.borrow_mut();
            state.glide.jump(self.position());
            state.beat = None;
        }

        pub fn jump(&self, position: f32) {
            let position = position.clamp(-self.reach(), 0.);
            if self.position() != position {
                self.place(position);
            }
            self.stop();
        }

        pub fn destination(&self) -> Pixels {
            px(self.0.state.borrow().glide.target)
        }

        pub fn slide(&self, step: Pixels, window: &mut Window, cx: &mut App) {
            self.sync();
            let target = self.0.state.borrow().glide.target + f32::from(step);
            self.aim(target, window, cx);
        }

        fn aim(&self, target: f32, window: &mut Window, cx: &mut App) {
            let reach = self.reach();
            if effective_motion().detail_ms == 0 || cx.reduce_motion() {
                self.jump(target);
                cx.notify(self.0.owner);
                return;
            }
            {
                let mut state = self.0.state.borrow_mut();
                state.glide.aim(target, reach);
                if !state.glide.running() {
                    state.beat = None;
                    return;
                }
                if state.beat.is_none() {
                    state.beat = Some(Instant::now());
                }
            }
            self.schedule(window);
        }

        // GPUI's pinned version invokes the native scroll listener before the
        // custom bubble listener. Recover its actual delta, including system
        // wheel settings and axis filtering, rather than guessing a line height.
        fn wheel(&self, event: &ScrollEvent, window: &mut Window, cx: &mut App) {
            let landed = self.position();
            let (shown, target) = {
                let state = self.0.state.borrow();
                (state.glide.shown, state.glide.target)
            };
            let delta = landed - shown;
            if event.delta.precise() || cx.reduce_motion() || effective_motion().detail_ms == 0 {
                self.jump(landed);
                return;
            }
            if delta == 0. {
                return;
            }
            self.place(shown);
            self.aim(target + delta, window, cx);
        }

        pub fn track(&self, element: Stateful<Div>) -> Stateful<Div> {
            let scroll = self.clone();
            element
                .restrict_scroll_to_axis()
                .track_scroll(&self.0.handle)
                .on_scroll(move |event, window, cx| scroll.wheel(event, window, cx))
        }

        fn schedule(&self, window: &Window) {
            {
                let mut state = self.0.state.borrow_mut();
                if state.armed {
                    return;
                }
                state.armed = true;
            }
            let surface = Rc::downgrade(&self.0);
            window.on_next_frame(move |window, cx| Self::frame(surface, window, cx));
        }

        fn frame(surface: Weak<ScrollSurface>, window: &mut Window, cx: &mut App) {
            let Some(surface) = surface.upgrade() else {
                return;
            };
            let scroll = Self(surface);
            let (position, running) = {
                let mut state = scroll.0.state.borrow_mut();
                state.armed = false;
                if !state.glide.running() {
                    return;
                }
                let actual = scroll.position();
                if actual != state.glide.shown {
                    state.glide.jump(actual);
                    state.beat = None;
                    return;
                }
                let now = Instant::now();
                let elapsed = state.beat.replace(now).map_or_else(
                    || std::time::Duration::from_millis(16),
                    |last| now.saturating_duration_since(last),
                );
                let duration = if cx.reduce_motion() {
                    0
                } else {
                    effective_motion().detail_ms
                };
                let position = state.glide.advance(elapsed, duration, scroll.reach());
                let running = state.glide.running();
                if !running {
                    state.beat = None;
                }
                (position, running)
            };
            if position != scroll.position() {
                scroll.place(position);
                cx.notify(scroll.0.owner);
            }
            if running {
                scroll.schedule(window);
            }
        }
    }
}

#[cfg(windows)]
pub use native::SmoothScroll;
#[cfg(windows)]
pub(crate) use native::detail_spring;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glide_uses_elapsed_time_not_frame_count() {
        let mut slow = Glide::default();
        let mut fast = Glide::default();
        for glide in [&mut slow, &mut fast] {
            glide.aim(-600., 1000.);
        }
        for _ in 0..6 {
            slow.advance(Duration::from_millis(16), 180, 1000.);
        }
        for _ in 0..12 {
            fast.advance(Duration::from_millis(8), 180, 1000.);
        }
        assert!((slow.shown - fast.shown).abs() < 0.01);
        assert!(slow.shown > -600. && slow.shown < -400.);
    }

    #[test]
    fn glide_accumulates_and_reverses_without_jumping() {
        let mut glide = Glide::default();
        glide.aim(-200., 400.);
        let shown = glide.advance(Duration::from_millis(16), 180, 400.);
        glide.aim(glide.target - 300., 400.);
        assert_eq!(glide.shown, shown);
        assert_eq!(glide.target, -400.);
        glide.aim(0., 400.);
        assert!(glide.advance(Duration::from_millis(16), 180, 400.) > shown);
        glide.advance(Duration::from_millis(16), 0, 400.);
        assert!(!glide.running());
        assert_eq!(glide.shown, 0.);
    }

    #[test]
    fn glide_lands_exactly_and_respects_changed_bounds() {
        let mut glide = Glide::default();
        glide.jump(-200.);
        glide.aim(-800., 1000.);
        for _ in 0..120 {
            glide.advance(Duration::from_millis(8), 180, 350.);
        }
        assert_eq!(glide.shown, -350.);
        assert!(!glide.running());
        glide.jump(-100.);
        assert_eq!(glide.target, -100.);
        assert!(!glide.running());
    }

    #[test]
    fn pointer_presentation_is_continuous_and_release_wins_over_pending_frame() {
        let mut drag = PointerDrag::default();
        assert!(!drag.active());
        assert!(drag.move_to(0.125));
        assert!(!drag.move_to(0.129));
        assert_eq!(drag.fraction(), Some(0.129));
        assert_eq!(drag.take_frame(), Some(0.129));
        assert!(!drag.move_to(0.129));
        assert!(drag.move_to(0.75));
        assert_eq!(drag.finish(Some(1.2)), Some(1.));
        assert!(!drag.active());
        assert_eq!(drag.take_frame(), None);
    }

    #[test]
    fn pointer_capture_probe_tracks_drag_lifecycle_without_entity_access() {
        let mut drag = PointerDrag::default();
        let active = drag.active_probe();
        assert!(!active());
        drag.move_to(0.25);
        assert!(active());
        drag.finish(Some(0.5));
        assert!(!active());
        drag.move_to(0.75);
        assert!(active());
        drag.cancel();
        assert!(!active());
    }

    #[test]
    fn pointer_cancel_and_lost_release_do_not_apply_stale_samples() {
        let mut drag = PointerDrag::default();
        assert!(drag.move_to(0.2));
        drag.cancel();
        assert_eq!(drag.finish(None), None);
        // A new drag can reuse the callback already queued by the old drag.
        assert!(!drag.move_to(0.6));
        assert_eq!(drag.take_frame(), Some(0.6));
        assert!(drag.move_to(0.7));
        assert_eq!(drag.finish(None), Some(0.7));
        assert_eq!(drag.take_frame(), None);
    }

    #[test]
    fn pointer_bursts_schedule_once_and_cancel_stale_samples() {
        let mut frame = DragFrame::default();
        assert!(frame.push(1));
        for value in 2..=100 {
            assert!(!frame.push(value));
        }
        assert_eq!(frame.take(), Some(100));
        assert!(frame.push(101));
        assert_eq!(frame.cancel(), Some(101));
        assert_eq!(frame.take(), None);
        assert!(frame.push(102));
        frame.cancel();
        assert!(!frame.push(103));
        assert_eq!(frame.take(), Some(103));
    }
}

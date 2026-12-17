//! Preserve the scroll extent and tab order without constructing offscreen buttons.
fn outside(top: f32, height: f32, start: f32, end: f32) -> bool {
    let margin = height * 2.;
    top + height + margin < start || top - margin > end
}

#[cfg(windows)]
mod native {
    use super::outside;
    use ::ui::components;
    use ::ui::design::{
        DensityMetrics, METRICS as M, TextRole, density_metrics, ui_px, zoom_scale,
    };
    use app_core::app::queue::WaitingTarget;
    use gpui::{
        Div, EntityId, FocusHandle, Pixels, ScrollHandle, Window, canvas, div, prelude::*, px,
    };
    use std::{cell::RefCell, collections::HashMap, rc::Rc};

    type Measurements = Rc<RefCell<HashMap<WaitingTarget, (Pixels, Pixels)>>>;

    pub(crate) struct RowViewport {
        owner: EntityId,
        rows: Measurements,
        scroll: ScrollHandle,
        layout: Option<(Pixels, f32, f32, DensityMetrics)>,
        enabled: bool,
    }
    impl RowViewport {
        pub(crate) fn new(owner: EntityId) -> Self {
            Self {
                owner,
                rows: Default::default(),
                scroll: ScrollHandle::new(),
                layout: None,
                enabled: false,
            }
        }

        pub(crate) fn sync(
            &mut self,
            scroll: &ScrollHandle,
            window: &Window,
            changed: bool,
            dragging: bool,
        ) {
            let layout = (
                window.viewport_size().width,
                zoom_scale(),
                TextRole::Body.resolve().line_height,
                density_metrics(),
            );
            if changed || self.layout != Some(layout) {
                self.rows.borrow_mut().clear();
                self.layout = Some(layout);
            }
            self.scroll = scroll.clone();
            self.enabled = !dragging && !window.is_a11y_active();
        }

        pub(in crate::queue) fn offscreen(
            &self,
            key: WaitingTarget,
            window: &Window,
        ) -> Option<Pixels> {
            if !self.enabled {
                return None;
            }
            let (y, height) = *self.rows.borrow().get(&key)?;
            let top = y + self.scroll.offset().y;
            outside(
                top.into(),
                height.into(),
                0.,
                window.viewport_size().height.into(),
            )
            .then_some(height)
        }

        // An unstacked pending row has exactly two truncated lines alongside
        // one control strip. Only skip rows certainly below the first viewport.
        pub(in crate::queue) fn initial_pending_height(
            &self,
            index: usize,
            window: &Window,
        ) -> Option<Pixels> {
            if !self.enabled || self.scroll.offset().y != px(0.) {
                return None;
            }
            let height =
                (px(TextRole::Body.resolve().line_height + TextRole::Status.resolve().line_height)
                    + ui_px(M.tight))
                .max(components::control_height());
            (height * index as f32 > window.viewport_size().height + height * 2.).then_some(height)
        }

        pub(in crate::queue) fn placeholder(
            &self,
            key: WaitingTarget,
            height: Pixels,
            handles: Vec<FocusHandle>,
            window: &Window,
        ) -> Option<Div> {
            if handles.iter().any(|handle| handle.is_focused(window)) {
                return None;
            }
            let row = div()
                .h(height)
                .w_full()
                .flex_shrink_0()
                .children(handles.iter().map(|focus| div().track_focus(focus)));
            Some(self.observe(key, row, true))
        }

        pub(in crate::queue) fn measure(
            &self,
            key: WaitingTarget,
            row: Div,
            variable: bool,
        ) -> Div {
            if variable {
                self.rows.borrow_mut().remove(&key);
                return row;
            }
            self.observe(key, row, false)
        }

        fn observe(&self, key: WaitingTarget, row: Div, placeholder: bool) -> Div {
            let rows = self.rows.clone();
            let scroll = self.scroll.clone();
            let owner = self.owner;
            row.relative().child(
                canvas(
                    move |bounds, window, cx| {
                        let height = bounds.size.height;
                        let top = bounds.origin.y;
                        rows.borrow_mut()
                            .insert(key, (top - scroll.offset().y, height));
                        // A native scroll adjustment or a preceding error can move an
                        // omitted row into the viewport after layout.
                        if placeholder
                            && top + height >= px(0.)
                            && top <= window.viewport_size().height
                        {
                            cx.notify(owner);
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .bottom_0()
                .left_0()
                .right_0(),
            )
        }
    }
}
#[cfg(windows)]
pub(crate) use native::RowViewport;

#[cfg(test)]
#[test]
fn overscan_keeps_variable_height_rows_near_both_edges() {
    assert!(!outside(-115., 40., 0., 400.));
    assert!(outside(-125., 40., 0., 400.));
    assert!(!outside(475., 40., 0., 400.));
    assert!(outside(485., 40., 0., 400.));
    assert!(!outside(485., 90., 0., 400.));
}

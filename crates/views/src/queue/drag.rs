//! Reorder previews use stable, unanimated row bounds. Only a successful drop
//! changes the authoritative queue; the scheduler is never driven by a drag.
#[derive(Clone, Copy, Debug)]
struct RowGeometry {
    top: f32,
    height: f32,
}

impl RowGeometry {
    fn bottom(self) -> f32 {
        self.top + self.height
    }
}

fn destination(rows: &[RowGeometry], source: usize, moving_top: f32) -> usize {
    let moving_bottom = moving_top + rows[source].height;
    let overlap = |row: RowGeometry| (row.height * 0.2).clamp(8., 24.);
    let mut target = source;
    for index in (0..source).rev() {
        if moving_top > rows[index].bottom() - overlap(rows[index]) {
            break;
        }
        target = index;
    }
    for (index, row) in rows.iter().copied().enumerate().skip(source + 1) {
        if moving_bottom < row.top + overlap(row) {
            break;
        }
        target = index;
    }
    target
}

fn shift(rows: &[RowGeometry], source: usize, target: usize, index: usize) -> f32 {
    if source == target {
        return 0.;
    }
    if index == source {
        return if target < source {
            rows[target].top - rows[source].top
        } else {
            rows[target].bottom() - rows[source].bottom()
        };
    }
    if source < target && index > source && index <= target {
        // Include the actual layout gap, not a fixed row-height assumption.
        return rows[source].top - rows[source + 1].top;
    }
    if target < source && index >= target && index < source {
        return rows[source].bottom() - rows[source - 1].bottom();
    }
    0.
}

fn projected_index(source: usize, target: usize, index: usize) -> usize {
    if index == source {
        target
    } else if source < index && index <= target {
        index - 1
    } else if target <= index && index < source {
        index + 1
    } else {
        index
    }
}

#[cfg(windows)]
mod native {
    use super::super::view::{RowIdentity, with_row_separator};
    use super::*;
    use ::ui::{
        components::{self, IconRole},
        design::{METRICS as M, Palette, effective_motion, radius_px, ui_px},
    };
    use app_core::app::queue::WaitingTarget;
    use gpui::{
        AnimationExt, Bounds, Context, Div, EntityId, Pixels, Point, Render, Role, ScrollHandle,
        Size, SpringAnimation, SpringConfig, SpringPlayback, Stateful, Window, canvas, div,
        prelude::*, px, rgba, svg,
    };
    use std::{cell::RefCell, collections::HashMap, rc::Rc};

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) struct QueueDragItem(pub WaitingTarget);

    struct Session {
        ids: Vec<WaitingTarget>,
        rows: Vec<RowGeometry>,
        source: usize,
        target: usize,
        grab_y: f32,
        scroll_y: f32,
        left: Pixels,
        right: Pixels,
        accepted: bool,
        viewport_size: Size<Pixels>,
    }

    #[derive(Default)]
    struct State {
        groups: [Vec<WaitingTarget>; 2],
        bounds: HashMap<WaitingTarget, Bounds<Pixels>>,
        session: Option<Session>,
        scroll: Option<ScrollHandle>,
    }

    #[derive(Clone)]
    pub(crate) struct QueueDrag {
        owner: EntityId,
        state: Rc<RefCell<State>>,
    }

    impl QueueDrag {
        pub(crate) fn new(owner: EntityId) -> Self {
            Self {
                owner,
                state: Rc::default(),
            }
        }

        /// Refresh membership only after projection changes. A changed group invalidates
        /// the preview rather than accidentally moving a different job.
        pub(crate) fn sync(
            &self,
            groups: Option<&[Vec<WaitingTarget>; 2]>,
            scroll: &ScrollHandle,
            viewport_size: Size<Pixels>,
        ) -> bool {
            let mut state = self.state.borrow_mut();
            let groups_changed = groups.is_some_and(|groups| &state.groups != groups);
            let invalid = state
                .session
                .as_ref()
                .is_some_and(|session| groups_changed || session.viewport_size != viewport_size);
            if invalid {
                state.session = None;
            }
            if let Some(groups) = groups.filter(|_| groups_changed) {
                let ids: std::collections::HashSet<_> = groups.iter().flatten().copied().collect();
                state.bounds.retain(|id, _| ids.contains(id));
                state.groups = (*groups).clone();
            }
            state.scroll = Some(scroll.clone());
            invalid
        }

        pub(crate) fn active(&self) -> bool {
            self.state.borrow().session.is_some()
        }

        pub(crate) fn clear(&self) -> bool {
            self.state.borrow_mut().session.take().is_some()
        }

        fn group(&self, id: WaitingTarget) -> Option<Vec<WaitingTarget>> {
            self.state
                .borrow()
                .groups
                .iter()
                .find(|group| group.contains(&id))
                .cloned()
        }

        fn begin(
            &self,
            id: WaitingTarget,
            pointer: Point<Pixels>,
            viewport_size: Size<Pixels>,
        ) -> Option<Bounds<Pixels>> {
            let ids = self.group(id)?;
            let source = ids.iter().position(|candidate| *candidate == id)?;
            if ids.len() < 2 {
                return None;
            }
            let mut state = self.state.borrow_mut();
            let bounds = *state.bounds.get(&id)?;
            let rows = ids
                .iter()
                .map(|id| {
                    let bounds = state.bounds.get(id)?;
                    Some(RowGeometry {
                        top: bounds.origin.y.into(),
                        height: bounds.size.height.into(),
                    })
                })
                .collect::<Option<Vec<_>>>()?;
            if rows.iter().any(|row| row.height <= 0.) {
                return None;
            }
            let scroll_y = state.scroll.as_ref()?.offset().y.into();
            state.session = Some(Session {
                ids,
                rows,
                source,
                target: source,
                grab_y: f32::from(pointer.y - bounds.origin.y).clamp(0., bounds.size.height.into()),
                scroll_y,
                left: bounds.origin.x,
                right: bounds.origin.x + bounds.size.width,
                accepted: true,
                viewport_size,
            });
            Some(bounds)
        }

        /// The pointer follows the preview even while surrounding rows animate.
        /// Scrolling translates the captured geometry without retargeting to
        /// the moving presentation bounds.
        pub(crate) fn update(&self, pointer: Point<Pixels>) -> bool {
            let mut state = self.state.borrow_mut();
            let Some(scroll) = state.scroll.as_ref() else {
                return false;
            };
            let scroll_y = f32::from(scroll.offset().y);
            let viewport = scroll.bounds();
            let Some(session) = state.session.as_mut() else {
                return false;
            };
            let pointer_y = f32::from(pointer.y) - (scroll_y - session.scroll_y);
            let accepted = viewport.contains(&pointer)
                && pointer.x >= session.left
                && pointer.x <= session.right;
            let target = if accepted {
                destination(&session.rows, session.source, pointer_y - session.grab_y)
            } else {
                session.source
            };
            let changed = session.target != target || session.accepted != accepted;
            session.target = target;
            session.accepted = accepted;
            changed
        }

        pub(crate) fn scroll_at_edge(&self, pointer: Point<Pixels>) -> bool {
            let state = self.state.borrow();
            let (Some(session), Some(scroll)) = (&state.session, &state.scroll) else {
                return false;
            };
            let viewport = scroll.bounds();
            if !viewport.contains(&pointer) || pointer.x < session.left || pointer.x > session.right
            {
                return false;
            }
            let edge = ui_px(48.).min(viewport.size.height / 3.);
            let top = viewport.origin.y + edge;
            let bottom = viewport.origin.y + viewport.size.height - edge;
            let dy = if pointer.y < top {
                ((top - pointer.y) / 5.).max(px(1.))
            } else if pointer.y > bottom {
                -((pointer.y - bottom) / 5.).max(px(1.))
            } else {
                return false;
            };
            let mut offset = scroll.offset();
            let next = (offset.y + dy).clamp(-scroll.max_offset().y, px(0.));
            if next == offset.y {
                return false;
            }
            offset.y = next;
            scroll.set_offset(offset);
            true
        }

        /// Recheck the final pointer and the exact group snapshot on release.
        /// Return only a distance and direction for the existing move commands.
        pub(crate) fn finish(
            &self,
            item: QueueDragItem,
            pointer: Point<Pixels>,
            current: &[WaitingTarget],
        ) -> Option<(bool, usize)> {
            self.update(pointer);
            let session = self.state.borrow_mut().session.take()?;
            if !session.accepted || session.ids != current || session.ids[session.source] != item.0
            {
                return None;
            }
            let distance = session.source.abs_diff(session.target);
            (distance > 0).then_some((session.target < session.source, distance))
        }

        pub(in crate::queue) fn grip(
            &self,
            id: WaitingTarget,
            identity: RowIdentity,
            palette: Palette,
            enabled: bool,
            stacked: bool,
        ) -> Option<Stateful<Div>> {
            let group = match id {
                WaitingTarget::Admitted(_) => 0,
                WaitingTarget::Pending(_) => 1,
            };
            if !enabled || self.state.borrow().groups[group].len() < 2 {
                return None;
            }
            let drag = self.clone();
            let handle = div()
                .id(key(id, "queue-grip", "pending-grip"))
                .role(Role::Group)
                .aria_label(format!("Drag to reorder {}", identity.name))
                .aria_description("Use Move up or Move down for keyboard reordering.")
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .size(components::control_height())
                .rounded(radius_px())
                .text_color(rgba(palette.secondary()))
                .hover(move |style| {
                    style
                        .bg(rgba(palette.hover()))
                        .text_color(rgba(palette.foreground))
                })
                .cursor_pointer()
                .child(grip_icon(palette.secondary()))
                .on_drag(QueueDragItem(id), move |item, offset, window, cx| {
                    let pointer = window.mouse_position();
                    let bounds = drag.begin(item.0, pointer, window.viewport_size());
                    cx.notify(drag.owner);
                    // GPUI positions the preview at the grip's origin; translate
                    // its content back to the original row origin at pickup.
                    let (width, height, dx, dy) =
                        bounds.map_or((ui_px(220.), ui_px(48.), px(0.), px(0.)), |bounds| {
                            (
                                bounds.size.width,
                                bounds.size.height,
                                bounds.origin.x - pointer.x + offset.x,
                                bounds.origin.y - pointer.y + offset.y,
                            )
                        });
                    cx.new(|_| DragPreview {
                        identity: identity.clone(),
                        stacked,
                        palette,
                        width,
                        height,
                        dx,
                        dy,
                    })
                });
            Some(components::with_tooltip(handle, "Drag to reorder", palette))
        }

        pub(in crate::queue) fn measure(&self, id: WaitingTarget, row: Div) -> Div {
            let measure = self.state.clone();
            row.relative().w_full().flex_shrink_0().child(
                canvas(
                    move |bounds, _, _| {
                        measure.borrow_mut().bounds.insert(id, bounds);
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

        pub(crate) fn wrap(
            &self,
            id: WaitingTarget,
            row: Div,
            palette: Palette,
            index: usize,
            group_preceded: bool,
        ) -> Div {
            let state = self.state.borrow();
            let (offset, placeholder_height, dragging, position) = state
                .session
                .as_ref()
                .and_then(|session| {
                    if session.ids.get(index) != Some(&id) {
                        return None;
                    }
                    Some((
                        shift(&session.rows, session.source, session.target, index),
                        (index == session.source).then(|| px(session.rows[index].height)),
                        true,
                        projected_index(session.source, session.target, index),
                    ))
                })
                .unwrap_or((0., None, false, index));
            let placeholder = placeholder_height.is_some();
            drop(state);

            let duration = effective_motion().detail_ms;
            let frequency = 6. / (duration.max(1) as f32 / 1000.);
            let spring =
                SpringAnimation::new(SpringConfig::new(frequency * frequency, 2. * frequency, 1.))
                    .to(offset)
                    .from(0.)
                    .with_epsilon(0.5)
                    .playback(if !dragging || placeholder || duration == 0 {
                        SpringPlayback::Completed
                    } else {
                        SpringPlayback::Running
                    });
            self.measure(id, div())
                .when_some(placeholder_height, |slot, height| slot.h(height))
                .child(
                    with_row_separator(
                        div()
                            .relative()
                            .w_full()
                            .when_some(placeholder_height, |slot, height| slot.h(height))
                            .child(row.opacity(if placeholder { 0. } else { 1. }))
                            .when(placeholder, |slot| {
                                slot.child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .bottom_0()
                                        .left_0()
                                        .right_0()
                                        .rounded(radius_px())
                                        .border(ui_px(M.rule))
                                        .border_dashed()
                                        .border_color(rgba(palette.secondary()))
                                        .bg(rgba(palette.hover())),
                                )
                            }),
                        palette,
                        group_preceded || position > 0,
                    )
                    .with_spring(
                        key(id, "queue-shift", "pending-shift"),
                        spring,
                        |element, y| element.top(px(y)),
                    ),
                )
        }
    }

    fn key(
        id: WaitingTarget,
        admitted: &'static str,
        pending: &'static str,
    ) -> (&'static str, u64) {
        match id {
            WaitingTarget::Admitted(id) => (admitted, id.get()),
            WaitingTarget::Pending(id) => (pending, id.get()),
        }
    }

    fn grip_icon(color: u32) -> gpui::Svg {
        // Center the visible glyph against the two-line text, without moving
        // the handle hit area or changing row layout.
        svg()
            .relative()
            .top(ui_px(2.))
            .path(IconRole::Grip.path())
            .size(ui_px(16.))
            .text_color(rgba(color))
            .flex_shrink_0()
    }

    struct DragPreview {
        identity: RowIdentity,
        stacked: bool,
        palette: Palette,
        width: Pixels,
        height: Pixels,
        dx: Pixels,
        dy: Pixels,
    }

    impl Render for DragPreview {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let palette = self.palette;
            div()
                .relative()
                .left(self.dx)
                .top(self.dy)
                .w(self.width)
                .h(self.height)
                .overflow_hidden()
                .flex()
                .items_center()
                .when(self.stacked, |preview| preview.items_start())
                .py(self.identity.padding())
                .rounded(radius_px())
                .bg(rgba(palette.popover))
                .text_color(rgba(palette.foreground))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .min_w_0()
                        .flex_1()
                        .gap(ui_px(M.tight))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .flex_shrink_0()
                                .size(components::control_height())
                                .child(grip_icon(palette.secondary())),
                        )
                        .child(self.identity.render(palette, false)),
                )
                // The outline is decorative and cannot alter the captured row size.
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left_0()
                        .right_0()
                        .rounded(radius_px())
                        .border(ui_px(M.rule))
                        .border_color(rgba(palette.border())),
                )
        }
    }
}

#[cfg(windows)]
pub(crate) use native::{QueueDrag, QueueDragItem};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_overlap_reorders_before_the_neighbor_midpoint() {
        let rows = [
            RowGeometry {
                top: 0.,
                height: 40.,
            },
            RowGeometry {
                top: 48.,
                height: 40.,
            },
            RowGeometry {
                top: 96.,
                height: 60.,
            },
        ];
        assert_eq!(destination(&rows, 0, 15.), 0);
        assert_eq!(destination(&rows, 0, 16.), 1);
        assert_eq!(destination(&rows, 0, 90.), 2);
        assert_eq!(destination(&rows, 2, -100.), 0);
        assert_eq!(destination(&rows, 2, 88.), 2);
    }

    #[test]
    fn projected_order_tracks_first_row_in_both_directions() {
        // Moving either endpoint must leave exactly one first row, even
        // though the original layout slots are retained until drop.
        for (source, target, expected) in [(0, 2, [2, 0, 1]), (2, 0, [1, 2, 0]), (1, 1, [0, 1, 2])]
        {
            assert_eq!(
                std::array::from_fn::<_, 3, _>(|i| projected_index(source, target, i)),
                expected
            );
        }
    }

    #[test]
    fn projection_moves_only_intervening_rows_and_preserves_variable_heights() {
        let rows = [
            RowGeometry {
                top: 0.,
                height: 40.,
            },
            RowGeometry {
                top: 48.,
                height: 60.,
            },
            RowGeometry {
                top: 116.,
                height: 30.,
            },
        ];
        assert_eq!(
            (0..3).map(|i| shift(&rows, 0, 2, i)).collect::<Vec<_>>(),
            [106., -48., -48.]
        );
        assert_eq!(
            (0..3).map(|i| shift(&rows, 2, 0, i)).collect::<Vec<_>>(),
            [38., 38., -116.]
        );
        assert_eq!(
            (0..3).map(|i| shift(&rows, 1, 1, i)).collect::<Vec<_>>(),
            [0., 0., 0.]
        );
    }
}

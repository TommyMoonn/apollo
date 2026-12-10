//! Search and enumeration state for the appearance typeface selector.
use super::design::{FONT_FAMILY, WORDMARK_FAMILY};

/// Keep the bundled UI family available even when enumeration returns no families.
#[derive(Default)]
struct FamilyList {
    installed: Vec<(String, String)>,
    loaded: bool,
    incomplete: bool,
}

impl FamilyList {
    fn settle(&mut self, names: Vec<String>) {
        let mut installed: Vec<_> = names
            .into_iter()
            .filter(|name| {
                !name.trim().is_empty()
                    && !name.chars().any(char::is_control)
                    && name != FONT_FAMILY
                    && name != WORDMARK_FAMILY
            })
            .collect();
        installed.sort_unstable();
        installed.dedup();
        installed.sort_by_cached_key(|name| name.to_lowercase());
        self.incomplete = installed.is_empty();
        if !self.incomplete {
            self.installed = installed
                .into_iter()
                .map(|name| {
                    let key = name.to_lowercase();
                    (name, key)
                })
                .collect();
        }
        self.loaded = true;
    }

    fn matching(&self, query: &str) -> Vec<&str> {
        let query = query.trim().to_lowercase();
        std::iter::once(FONT_FAMILY)
            .filter(|name| name.to_lowercase().contains(&query))
            .chain(
                self.installed
                    .iter()
                    .filter_map(|(name, key)| key.contains(&query).then_some(name.as_str())),
            )
            .collect()
    }
}

// Map the list's negative scroll offset to a compact proportional thumb.
// The minimum thumb size keeps very long font lists usable.
fn thumb_geometry(viewport: f64, max_scroll: f64, offset: f64) -> Option<(f64, f64)> {
    if viewport <= 0. || max_scroll <= 0. {
        return None;
    }
    let height = (viewport * viewport / (viewport + max_scroll))
        .max(18. * f64::from(super::design::zoom_scale()))
        .min(viewport);
    let top = (-offset / max_scroll).clamp(0., 1.) * (viewport - height);
    Some((top, height))
}

#[cfg(windows)]
mod view {
    use std::{cell::Cell, rc::Rc};

    use gpui::{
        Anchor, Bounds, Context, DispatchPhase, Entity, EventEmitter, FocusHandle, HitboxBehavior,
        ListSizingBehavior, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
        Render, Role, ScrollStrategy, Subscription, UniformListScrollHandle, Window, anchored,
        canvas, deferred, div, fill, point, prelude::*, rgba, size, uniform_list,
    };

    use super::FamilyList;
    use crate::ui::{
        components::{self, ActionState, Button, IconRole, Tone},
        design::{METRICS as M, Palette, radius_px, ui_px},
        dropdown::menu_option,
        text_input::{Changed, TextInput},
    };

    pub(in crate::ui) struct FamilySelected(pub String);

    pub(in crate::ui) struct TypefacePicker {
        families: FamilyList,
        loading: bool,
        selected: String,
        palette: Palette,
        open: bool,
        trigger: FocusHandle,
        bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
        search: Entity<TextInput>,
        query: String,
        matches: Vec<String>,
        highlighted: usize,
        scroll: UniformListScrollHandle,
        scrollbar_drag: Rc<Cell<Option<Pixels>>>,
        _search_subscription: Subscription,
    }

    impl EventEmitter<FamilySelected> for TypefacePicker {}

    impl TypefacePicker {
        pub fn new(cx: &mut Context<Self>) -> Self {
            let search = cx.new(|cx| {
                let mut input = TextInput::new_labeled(String::new(), "Search typefaces", cx);
                input.set_placeholder("Search fonts…");
                input.set_borderless();
                input
            });
            let subscription = cx.subscribe(&search, |picker, _, changed: &Changed, cx| {
                picker.query.clone_from(&changed.0);
                picker.rebuild_matches();
                cx.notify();
            });
            Self {
                families: FamilyList::default(),
                loading: false,
                selected: super::FONT_FAMILY.to_owned(),
                palette: Palette::DARK,
                open: false,
                trigger: cx.focus_handle().tab_stop(true).tab_index(0),
                bounds: Rc::new(Cell::new(None)),
                search,
                query: String::new(),
                matches: vec![super::FONT_FAMILY.to_owned()],
                highlighted: 0,
                scroll: UniformListScrollHandle::new(),
                scrollbar_drag: Rc::new(Cell::new(None)),
                _search_subscription: subscription,
            }
        }

        pub fn sync(&mut self, selected: &str, palette: Palette, cx: &mut Context<Self>) {
            if self.selected != selected || self.palette != palette {
                self.selected = selected.to_owned();
                self.palette = palette;
                cx.notify();
            }
            // Warm the font-family cache on entry to Settings, not at app startup.
            if !self.families.loaded && !self.loading {
                self.refresh(cx);
            }
        }

        fn rebuild_matches(&mut self) {
            self.matches = self
                .families
                .matching(&self.query)
                .into_iter()
                .map(str::to_owned)
                .collect();
            self.highlighted = if self.query.trim().is_empty() {
                self.matches
                    .iter()
                    .position(|name| name == &self.selected)
                    .unwrap_or(0)
            } else {
                0
            };
            self.scrollbar_drag.set(None);
            self.scroll = UniformListScrollHandle::new();
            if !self.matches.is_empty() {
                self.scroll
                    .scroll_to_item(self.highlighted, ScrollStrategy::Nearest);
            }
        }

        pub fn close(&mut self, cx: &mut Context<Self>) {
            if self.open {
                self.open = false;
                self.scrollbar_drag.set(None);
                cx.notify();
            }
        }

        fn refresh(&mut self, cx: &mut Context<Self>) {
            if self.loading {
                return;
            }
            self.loading = true;
            let text = cx.text_system().clone();
            let task = cx
                .background_executor()
                .spawn(async move { text.all_font_names() });
            cx.spawn(async move |weak, cx| {
                let names = task.await;
                let _ = weak.update(cx, |picker, cx| {
                    picker.families.settle(names);
                    picker.loading = false;
                    picker.rebuild_matches();
                    cx.notify();
                });
            })
            .detach();
            cx.notify();
        }

        fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
            self.close(cx);
            window.focus(&self.trigger, cx);
        }

        fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
            if self.open {
                self.dismiss(window, cx);
                return;
            }
            self.open = true;
            self.query.clear();
            self.rebuild_matches();
            self.search.update(cx, |input, cx| {
                input.sync("", true, self.palette);
                cx.notify();
            });
            let search_focus = self.search.read(cx).focus_handle();
            window.focus(&search_focus, cx);
            if !self.families.loaded || self.families.incomplete {
                self.refresh(cx);
            }
            cx.notify();
        }

        fn choose(&mut self, family: String, window: &mut Window, cx: &mut Context<Self>) {
            self.dismiss(window, cx);
            cx.emit(FamilySelected(family));
        }

        fn key_down(
            &mut self,
            event: &gpui::KeyDownEvent,
            window: &mut Window,
            cx: &mut Context<Self>,
        ) {
            let stroke = &event.keystroke;
            if stroke.key == "tab"
                && self.open
                && !stroke.modifiers.control
                && !stroke.modifiers.alt
                && !stroke.modifiers.platform
                && !stroke.modifiers.function
            {
                self.dismiss(window, cx);
                return;
            }
            if stroke.modifiers.modified() || self.search.read(cx).composing() {
                return;
            }
            if !self.open {
                if matches!(stroke.key.as_str(), "up" | "down") {
                    self.toggle(window, cx);
                    cx.stop_propagation();
                }
                return;
            }
            match stroke.key.as_str() {
                "escape" => self.dismiss(window, cx),
                "enter" => {
                    if let Some(family) = self.matches.get(self.highlighted).cloned() {
                        self.choose(family, window, cx);
                    }
                }
                "up" | "down" => {
                    if stroke.key == "up" {
                        self.highlighted = self.highlighted.saturating_sub(1);
                    } else {
                        self.highlighted =
                            (self.highlighted + 1).min(self.matches.len().saturating_sub(1));
                    }
                    self.scroll
                        .scroll_to_item(self.highlighted, ScrollStrategy::Nearest);
                    cx.notify();
                }
                _ => return,
            }
            cx.stop_propagation();
        }
    }

    // Like Zed's picker, the scrollbar uses the uniform list's live base handle.
    // Draw only the thumb, and keep a wider invisible lane for pointer interaction.
    fn scrollbar(
        scroll: &UniformListScrollHandle,
        drag: &Rc<Cell<Option<Pixels>>>,
        palette: Palette,
    ) -> impl IntoElement {
        let handle = scroll.0.borrow().base_handle.clone();
        let drag = Rc::clone(drag);
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds, hitbox, window, _| {
                let viewport = bounds.size.height.to_f64();
                let max_scroll = handle.max_offset().y.to_f64();
                let Some((top, height)) =
                    super::thumb_geometry(viewport, max_scroll, handle.offset().y.to_f64())
                else {
                    drag.set(None);
                    return;
                };
                let thumb = Bounds::new(
                    point(bounds.right() - ui_px(3.), bounds.top() + Pixels::from(top)),
                    size(ui_px(3.), Pixels::from(height)),
                );
                let hovered = bounds.contains(&window.mouse_position());
                window.paint_quad(fill(
                    thumb,
                    rgba(if hovered || drag.get().is_some() {
                        palette.secondary()
                    } else {
                        palette.border()
                    }),
                ));

                let scroll_to = move |handle: &gpui::ScrollHandle, y: Pixels, grab: Pixels| {
                    let travel = viewport - height;
                    if travel > 0. {
                        let fraction = ((y - bounds.top() - grab).to_f64() / travel).clamp(0., 1.);
                        handle.set_offset(point(ui_px(0.), Pixels::from(-max_scroll * fraction)));
                    }
                };
                let down_handle = handle.clone();
                let down_drag = Rc::clone(&drag);
                window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture
                        && event.button == MouseButton::Left
                        && hitbox.is_hovered_at(event.position, window)
                    {
                        let local_y = event.position.y - bounds.top();
                        let grab = if local_y >= Pixels::from(top)
                            && local_y <= Pixels::from(top + height)
                        {
                            local_y - Pixels::from(top)
                        } else {
                            Pixels::from(height / 2.)
                        };
                        down_drag.set(Some(grab));
                        scroll_to(&down_handle, event.position.y, grab);
                        window.prevent_default();
                        window.refresh();
                        cx.stop_propagation();
                    }
                });
                let move_drag = Rc::clone(&drag);
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    if let Some(grab) = move_drag.get() {
                        if event.dragging() {
                            scroll_to(&handle, event.position.y, grab);
                            window.refresh();
                            cx.stop_propagation();
                        } else {
                            move_drag.set(None);
                            window.refresh();
                        }
                    } else if bounds.contains(&event.position) != hovered {
                        window.refresh();
                    }
                });
                window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture
                        && event.button == MouseButton::Left
                        && drag.take().is_some()
                    {
                        window.refresh();
                        cx.stop_propagation();
                    }
                });
            },
        )
        .absolute()
        .top_0()
        .bottom_0()
        .right_0()
        .w(ui_px(8.))
    }

    impl Render for TypefacePicker {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let palette = self.palette;
            let bounds = Rc::clone(&self.bounds);
            let open = self.open;
            let mut button =
                Button::new("typeface-trigger", &self.selected, Tone::Standard).truncate_label();
            button.state = ActionState::Enabled(Box::new(cx.listener(|picker, _, window, cx| {
                picker.toggle(window, cx);
            })));
            let trigger = components::icon_action(button, IconRole::Expand, palette, window)
                .role(Role::ComboBox)
                .aria_label(format!("Typeface: {}", self.selected))
                .aria_expanded(open)
                .track_focus(&self.trigger)
                .w_full()
                .min_w_0()
                .overflow_hidden();
            let selector = div()
                .relative()
                .w_full()
                .max_w(ui_px(180.))
                .min_w_0()
                .child(trigger)
                .on_children_prepainted({
                    let bounds = Rc::clone(&bounds);
                    move |children, window, cx| {
                        if let Some(target) = children.first().copied() {
                            let previous = bounds.replace(Some(target));
                            if open && previous != Some(target) {
                                window.defer(cx, |window, _| window.refresh());
                            }
                        }
                    }
                })
                .id("typeface-selector")
                .when(open, |element| {
                    element.key_context(super::super::shortcuts::LOCAL_INPUT_CONTEXT)
                })
                .on_key_down(cx.listener(Self::key_down));
            let Some(target) = bounds.get().filter(|_| open) else {
                return selector;
            };
            self.search.update(cx, |input, _| {
                input.sync(&self.query, true, palette);
            });
            let mut results = div()
                .id("typeface-results")
                .role(Role::ListBox)
                .aria_label("Available typefaces")
                .flex()
                .flex_col()
                .p(ui_px(M.tight));
            if !self.matches.is_empty() {
                let list = uniform_list(
                    "typeface-options",
                    self.matches.len(),
                    cx.processor(|picker, range: std::ops::Range<usize>, window, cx| {
                        let text_offset = components::control_text_offset(window);
                        range
                            .map(|index| {
                                let name = picker.matches[index].clone();
                                menu_option(
                                    ("typeface-option", index),
                                    name.clone(),
                                    picker.selected == name,
                                    picker.highlighted == index,
                                    picker.palette,
                                    text_offset,
                                )
                                .flex_shrink_0()
                                .on_click(cx.listener(
                                    move |picker, _, window, cx| {
                                        picker.choose(name.clone(), window, cx);
                                    },
                                ))
                            })
                            .collect()
                    }),
                )
                .with_sizing_behavior(ListSizingBehavior::Infer)
                .w_full()
                .max_h(ui_px(160.).min(window.viewport_size().height * 0.45))
                .pr(ui_px(8.))
                .track_scroll(&self.scroll);
                results = results.child(
                    div()
                        .relative()
                        .w_full()
                        .min_w_0()
                        .child(list)
                        .child(scrollbar(&self.scroll, &self.scrollbar_drag, palette)),
                );
            } else if !self.loading {
                results = results.child(components::inline_message(
                    "No matching typefaces. Try another search.",
                    palette,
                ));
            }
            if self.loading && !self.families.loaded {
                results = results.child(components::spinner(
                    "loading-typefaces",
                    "Loading typefaces",
                    palette,
                ));
            }
            let search_header = div()
                .flex()
                .flex_col()
                .px(ui_px(M.tight))
                .child(self.search.clone());
            let mut menu = div()
                .id("typeface-menu")
                .flex()
                .flex_col()
                .w(ui_px(300.)
                    .min(window.viewport_size().width - ui_px(2. * M.inset))
                    .max(target.size.width))
                .rounded(radius_px())
                .border(ui_px(M.rule))
                .border_color(rgba(palette.border()))
                .bg(rgba(palette.popover))
                .occlude()
                .overflow_hidden()
                .on_mouse_down_out(cx.listener(
                    move |picker, event: &gpui::MouseDownEvent, window, cx| {
                        if !bounds
                            .get()
                            .is_some_and(|bounds| bounds.contains(&event.position))
                        {
                            picker.dismiss(window, cx);
                        }
                    },
                ))
                .child(search_header)
                .child(components::separator(palette))
                .child(results);
            if self.families.incomplete {
                let mut retry = Button::new("retry-typefaces", "Retry", Tone::Standard);
                if !self.loading {
                    retry.state = ActionState::Enabled(Box::new(
                        cx.listener(|picker, _, _, cx| picker.refresh(cx)),
                    ));
                }
                menu = menu
                    .child(components::inline_message(
                        "Installed typefaces could not be listed. Geist is available. Try again.",
                        palette,
                    ))
                    .child(retry.render(palette, window));
            }
            selector.child(
                deferred(
                    anchored()
                        .anchor(Anchor::TopRight)
                        .attach(target, Anchor::BottomRight)
                        .offset(point(ui_px(0.), ui_px(M.tight)))
                        .child(components::fade_in(
                            menu,
                            "typeface-entry",
                            crate::ui::design::effective_motion().detail_ms,
                            0.25,
                        )),
                )
                .priority(1),
            )
        }
    }
}

#[cfg(windows)]
pub(super) use view::{FamilySelected, TypefacePicker};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enumeration_preserves_geist_and_filters_actual_names() {
        let mut list = FamilyList::default();
        assert_eq!(list.matching(""), [FONT_FAMILY]);
        list.settle(vec![
            "Switzer".into(),
            "Geist".into(),
            "Arial".into(),
            "Arial".into(),
            "".into(),
            "Noto Sans 日本語".into(),
        ]);
        assert_eq!(
            list.matching(""),
            ["Geist", "Arial", "Noto Sans 日本語", "Switzer"]
        );
        assert_eq!(list.matching("  SWITZ "), ["Switzer"]);
        assert_eq!(list.matching("日本語"), ["Noto Sans 日本語"]);
        assert!(list.matching("unknown").is_empty());
        assert!(!list.incomplete);
    }

    #[test]
    fn thumb_tracks_scroll_extents_and_disappears_without_overflow() {
        assert_eq!(thumb_geometry(160., 0., 0.), None);
        assert_eq!(thumb_geometry(0., 200., 0.), None);
        assert_eq!(thumb_geometry(160., 160., 0.), Some((0., 80.)));
        assert_eq!(thumb_geometry(160., 160., -80.), Some((40., 80.)));
        assert_eq!(thumb_geometry(160., 160., -200.), Some((80., 80.)));
        assert_eq!(thumb_geometry(160., 16000., -16000.), Some((142., 18.)));
    }

    #[test]
    fn empty_enumeration_keeps_default_and_previous_results() {
        let mut list = FamilyList::default();
        list.settle(vec![FONT_FAMILY.into(), WORDMARK_FAMILY.into()]);
        assert!(list.loaded && list.incomplete);
        assert_eq!(list.matching(""), [FONT_FAMILY]);
        list.settle(vec!["Installed".into()]);
        list.settle(Vec::new());
        assert!(list.incomplete);
        assert_eq!(list.matching(""), [FONT_FAMILY, "Installed"]);
    }
}

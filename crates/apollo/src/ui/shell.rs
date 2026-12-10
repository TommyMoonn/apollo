//! Common GPUI page layout. Header and footer stay fixed when there is usable
//! body space; otherwise the page itself is the only scroll owner.
use std::{cell::Cell, rc::Rc};

use gpui::{Div, Pixels, SharedString, Stateful, Window, div, prelude::*, px, rgba};

use super::title_bar;
use ::ui::{
    components,
    design::{
        EntranceFrame, METRICS as M, Palette, TextRole, page_content_limit, page_content_width,
        ui_px,
    },
    motion::SmoothScroll,
};

/// The same usable width used by the centered page column and its responsive children.
pub(super) fn content_width(window: &Window) -> Pixels {
    px(page_content_width(f32::from(window.viewport_size().width)))
}

/// The shared column includes its insets; the width token describes usable content.
pub(super) fn content_column() -> Div {
    let column = div()
        .flex()
        .flex_col()
        .w_full()
        .min_w_0()
        .px(ui_px(M.inset))
        .py(ui_px(M.page_vertical_inset));
    if let Some(limit) = page_content_limit() {
        column.max_w(px(limit) + ui_px(2. * M.inset))
    } else {
        column
    }
}

/// One identity geometry for navigable surfaces, independent of title role or
/// the presence of metadata. Actions reflow as a group rather than moving the back arrow.
pub fn header_row(
    back: Option<Stateful<Div>>,
    title: impl Into<SharedString>,
    title_role: TextRole,
    subtitle: Option<String>,
    title_accessory: Option<Div>,
    actions: Div,
    palette: Palette,
) -> Div {
    let title = title.into();
    let title_height = TextRole::PageTitle.resolve().line_height;
    let identity_height =
        px(title_height + TextRole::Secondary.resolve().line_height) + ui_px(M.tight);
    let has_accessory = title_accessory.is_some();
    let identity = div()
        .flex()
        .items_center()
        .gap(ui_px(M.compact))
        .flex_1()
        .min_w(ui_px(M.header_identity_min_width))
        .min_h(identity_height)
        .children(back)
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .justify_center()
                .gap(ui_px(M.tight))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .min_h(px(title_height))
                        .when(has_accessory, |row| row.flex_wrap().gap(ui_px(M.related)))
                        .child(components::with_tooltip(
                            title_role
                                .apply(div())
                                .id("page-identity")
                                .min_w_0()
                                .truncate()
                                .child(title.clone()),
                            title.to_string(),
                            palette,
                        ))
                        .children(title_accessory),
                )
                .children(subtitle.map(|subtitle| {
                    components::with_tooltip(
                        TextRole::Secondary
                            .apply(div())
                            .id("page-subtitle")
                            .text_color(rgba(palette.secondary()))
                            .truncate()
                            .child(subtitle.clone()),
                        subtitle,
                        palette,
                    )
                })),
        );
    div()
        .flex()
        .items_center()
        .flex_wrap()
        .w_full()
        .min_w_0()
        .gap(ui_px(M.related))
        .child(identity)
        .child(actions.flex_shrink_0().max_w_full().ml_auto())
}

/// All navigable pages use the same chrome spacing and rule. A toolbar, when
/// present, keeps a control-height row and grows only when its content wraps.
pub fn header(identity: Div, toolbar: Option<Div>, palette: Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(ui_px(M.related))
        .child(identity)
        .children(toolbar.map(|row| row.min_h(ui_px(M.primary_height)).w_full().min_w_0()))
        .child(components::separator(palette))
}

/// Keep the actual measured chrome, not estimates based on filename lengths or
/// selector breakpoints. A resize may require one extra frame to switch modes.
/// Both modes have identical chrome width and only one scroll container.
pub fn page(
    header: Div,
    body: Div,
    footer: Option<Div>,
    whole_page_scroll: Rc<Cell<bool>>,
    scroll: &SmoothScroll,
    entrance: EntranceFrame,
    overlay: Option<(Div, gpui::Pixels)>,
) -> Stateful<Div> {
    let scroll_page = whole_page_scroll.get();
    let overlay_inset = ui_px(M.tight);
    let clearance = overlay.as_ref().map_or(px(0.), |(_, clearance)| *clearance);
    let mut overlay = overlay.map(|(element, _)| element);
    let body = div()
        .on_children_prepainted({
            let scroll = scroll.clone();
            move |_, _, _| {
                if !scroll_page {
                    scroll.sync();
                }
            }
        })
        .id("shell-body")
        .flex_1()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .child(
            body.flex_auto()
                .flex_shrink_0()
                .opacity(entrance.opacity)
                .when(!scroll_page && clearance > px(0.), |body| {
                    body.pt(clearance)
                }),
        );
    let body = if scroll_page {
        body.flex_auto().flex_shrink_0()
    } else {
        scroll.track(body.min_h_0().overflow_y_scroll())
    };
    // In normal mode the overlay sits at the top of the body viewport.
    // Its leading clearance scrolls with the content, not the overlay.
    let body_overlay = if scroll_page { None } else { overlay.take() };
    let body = if let Some(strip) = body_overlay {
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(body)
            .child(strip)
            .into_any_element()
    } else {
        body.into_any_element()
    };
    let has_footer = footer.is_some();
    let content = content_column()
        .when(scroll_page && clearance > px(0.), |content| {
            content.pt(ui_px(M.page_vertical_inset).max(clearance + overlay_inset))
        })
        .gap(ui_px(M.related))
        .child(
            header
                .flex_shrink_0()
                .w_full()
                .opacity(if entrance.startup {
                    entrance.opacity
                } else {
                    1.
                }),
        )
        .child(body)
        .children(footer.map(|footer| footer.flex_shrink_0().w_full().opacity(entrance.opacity)))
        .on_children_prepainted({
            let scroll = scroll.clone();
            move |bounds, window, cx| {
                let [header, _, ..] = bounds.as_slice() else {
                    return;
                };
                let footer_height = bounds.get(2).map_or(px(0.), |footer| footer.size.height);
                let gaps = if has_footer { 2. } else { 1. };
                let chrome = header.size.height
                    + footer_height
                    + ui_px(2. * (M.page_vertical_inset + M.rule) + gaps * M.related);
                // Reserve enough space for two control rows and their spacing.
                let fallback = window.viewport_size().height - title_bar::height(window)
                    < chrome + 2. * components::control_height() + ui_px(M.related) + clearance;
                if whole_page_scroll.replace(fallback) != fallback {
                    scroll.stop();
                    window.defer(cx, |window, _| window.refresh());
                }
            }
        });
    let page = div()
        .on_children_prepainted({
            let scroll = scroll.clone();
            move |_, _, _| {
                if scroll_page {
                    scroll.sync();
                }
            }
        })
        .id("shell-page")
        .size_full()
        .flex()
        .flex_col()
        .items_center();
    if scroll_page {
        let page = scroll
            .track(page.overflow_y_scroll())
            .child(content.min_h_full().flex_shrink_0());
        // Short windows scroll the entire page. Leading clearance keeps the
        // header reachable at the initial scroll position.
        if let Some(strip) = overlay {
            div()
                .id("shell-overlay-page")
                .relative()
                .size_full()
                .child(page)
                .child(strip.top(overlay_inset))
        } else {
            page
        }
    } else {
        page.child(content.h_full())
    }
}

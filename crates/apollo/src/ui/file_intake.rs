//! Source-first GPUI presentation. Actions are supplied by the root.
use gpui::{Div, Stateful, div, prelude::*, rgba};

use super::{
    components,
    design::{METRICS as M, Palette, TextRole, ui_px},
};

pub fn wordmark() -> Div {
    TextRole::Wordmark.apply(div()).child("apollo")
}

pub fn landing(open: Stateful<Div>, palette: Palette) -> Div {
    components::centered_content(
        div()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(ui_px(M.compact))
            .w_full()
            .max_w(ui_px(M.state_content_max_width))
            .child(open)
            .child(
                div()
                    .flex()
                    .items_center()
                    .min_h(gpui::px(TextRole::Status.resolve().line_height))
                    .text_color(rgba(palette.secondary()))
                    .child(
                        TextRole::Secondary
                            .apply(div())
                            .child("or drop videos anywhere"),
                    ),
            ),
    )
}

//! App-painted Windows caption, with window management owned by GPUI/Win32.
use gpui::{
    Div, FontWeight, Pixels, Role, Stateful, Window, WindowControlArea, div, prelude::*, px, rgba,
    svg,
};

use super::{
    components::{self, ActionIcon, ActionState},
    design::{METRICS as M, Palette},
};

pub(super) const HEIGHT: f32 = 32.;
const BUTTON_WIDTH: f32 = 36.;
const CLOSE_HOVER: u32 = 0xc42b1cff;
const CLOSE_PRESSED: u32 = 0xa82418ff;

pub(super) fn height(window: &Window) -> Pixels {
    if window.is_fullscreen() {
        px(0.)
    } else {
        px(HEIGHT)
    }
}

pub(super) fn render(palette: Palette, window: &Window, settings: ActionState) -> Div {
    let active = window.is_window_active();
    let foreground = if active {
        palette.foreground
    } else {
        palette.secondary()
    };
    let (maximize_label, maximize_glyph) = if window.is_maximized() {
        ("Restore", "\u{e923}")
    } else {
        ("Maximize", "\u{e922}")
    };

    div()
        .flex()
        .flex_col()
        .w_full()
        .h(px(HEIGHT))
        .flex_shrink_0()
        .bg(rgba(palette.chrome_fill()))
        .child(
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .items_center()
                .child(
                    div()
                        .id("window-caption-drag")
                        .window_control_area(WindowControlArea::Drag)
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .h_full(),
                )
                .child(settings_button(settings, palette, foreground))
                .child(caption_button(
                    "Minimize",
                    "\u{e921}",
                    WindowControlArea::Min,
                    palette,
                    foreground,
                    window.is_minimizable(),
                ))
                .child(caption_button(
                    maximize_label,
                    maximize_glyph,
                    WindowControlArea::Max,
                    palette,
                    foreground,
                    window.is_resizable(),
                ))
                .child(caption_button(
                    "Close",
                    "\u{e8bb}",
                    WindowControlArea::Close,
                    palette,
                    foreground,
                    true,
                )),
        )
        .child(
            div()
                .w_full()
                .h(px(M.rule))
                .flex_shrink_0()
                .bg(rgba(palette.caption_separator)),
        )
}

/// A client-area action with fixed caption geometry, independent of content zoom.
fn settings_button(state: ActionState, palette: Palette, foreground: u32) -> Stateful<Div> {
    let click = match state {
        ActionState::Enabled(click) | ActionState::Selected(click) => Some(click),
        ActionState::Disabled | ActionState::Busy => None,
    };
    let enabled = click.is_some();
    let button = div()
        .id("settings")
        .role(Role::Button)
        .aria_label("Settings")
        .occlude()
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .w(px(BUTTON_WIDTH))
        .h_full()
        .border(px(M.focus_width))
        .border_color(rgba(0x00000000))
        .child(
            svg()
                .path(ActionIcon::Settings.path())
                .size(px(16.))
                .text_color(rgba(if enabled {
                    foreground
                } else {
                    palette.disabled()
                })),
        );
    let button = if let Some(click) = click {
        button
            .tab_index(0)
            .cursor_pointer()
            .hover(move |style| style.bg(rgba(palette.hover())))
            .active(move |style| style.bg(rgba(palette.pressed())))
            .focus_visible(move |style| style.border_color(rgba(palette.foreground)))
            .on_click(click)
    } else {
        button
    };
    components::with_tooltip(button, "Settings", palette)
}

fn caption_button(
    label: &'static str,
    glyph: &'static str,
    area: WindowControlArea,
    palette: Palette,
    foreground: u32,
    enabled: bool,
) -> Stateful<Div> {
    // The Windows backend maps these hitboxes to HTMINBUTTON/HTMAXBUTTON/HTCLOSE.
    // Do not attach mouse handlers: WM_CLOSE must reach the existing shutdown guard,
    // and Windows must retain its non-client drag, resize and snap handling.
    let close = area == WindowControlArea::Close;
    let id = match area {
        WindowControlArea::Min => "window-minimize",
        WindowControlArea::Max => "window-maximize",
        WindowControlArea::Close => "window-close",
        WindowControlArea::Drag => "window-drag",
    };
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .window_control_area(area)
        .occlude()
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .w(px(BUTTON_WIDTH))
        .h_full()
        // Windows provides these caption glyphs on Windows 10 and 11.
        .font_family("Segoe MDL2 Assets")
        .font_weight(FontWeight::NORMAL)
        .text_size(px(10.))
        .line_height(px(14.))
        .text_color(rgba(if enabled {
            foreground
        } else {
            palette.disabled()
        }))
        .when(enabled, |button| {
            button
                .hover(move |style| {
                    style
                        .bg(rgba(if close { CLOSE_HOVER } else { palette.hover() }))
                        .text_color(rgba(if close {
                            0xffffffff
                        } else {
                            palette.foreground
                        }))
                })
                .active(move |style| {
                    style
                        .bg(rgba(if close {
                            CLOSE_PRESSED
                        } else {
                            palette.pressed()
                        }))
                        .text_color(rgba(if close {
                            0xffffffff
                        } else {
                            palette.foreground
                        }))
                })
        })
        .child(glyph)
}

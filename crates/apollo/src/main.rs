#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::process::ExitCode;

#[cfg(windows)]
fn main() -> ExitCode {
    use gpui::{App, TextRenderingMode};
    use std::{cell::Cell, rc::Rc};

    let failed = Rc::new(Cell::new(false));
    let startup_failed = Rc::clone(&failed);
    gpui_platform::application()
        .with_assets(::ui::icons::Assets)
        .run(move |cx: &mut App| {
            // Respect the OS text-smoothing preference instead of forcing ClearType.
            cx.set_text_rendering_mode(TextRenderingMode::PlatformDefault);
            cx.set_reduce_motion(views::reduce_motion());
            cx.on_window_closed(|cx, _window_id| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();

            cx.spawn(async move |cx| {
                if let Err(error) = views::open_root(cx).await {
                    startup_failed.set(true);
                    views::report_startup_error(&error);
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
        });
    if failed.get() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

#[cfg(not(windows))]
fn main() -> ExitCode {
    eprintln!("Apollo's native application requires Windows x64.");
    ExitCode::FAILURE
}

//! Adapt GPUI keyboard events using the same spelling for recording and dispatch.
use app_core::settings::shortcuts::binding_error;

/// Local input owners opt out of global shortcuts without consuming printable
/// key-down events (Windows must still translate them into character input).
pub(super) const LOCAL_INPUT_CONTEXT: &str = "ApolloLocalInput";

pub(super) fn local_input(window: &gpui::Window) -> bool {
    window
        .context_stack()
        .iter()
        .any(|context| context.contains(LOCAL_INPUT_CONTEXT))
}

/// GPUI gives AltGr/dead-key input priority over commands. Do not turn those
/// events into shortcuts even if they look like Ctrl+Alt combinations.
pub(super) fn stroke(event: &gpui::KeyDownEvent) -> Option<String> {
    let stroke = &event.keystroke;
    if event.prefer_character_input {
        return None;
    }
    let modifiers = stroke.modifiers;
    Some(format!(
        "{}{}{}{}{}{}",
        if modifiers.control { "ctrl+" } else { "" },
        if modifiers.alt { "alt+" } else { "" },
        if modifiers.shift { "shift+" } else { "" },
        if modifiers.platform { "win+" } else { "" },
        if modifiers.function { "fn+" } else { "" },
        stroke.key
    ))
}

pub(super) fn chord(event: &gpui::KeyDownEvent) -> Option<String> {
    stroke(event).filter(|value| value == "escape" || binding_error(value).is_none())
}

pub(super) fn plain_space(event: &gpui::KeyDownEvent) -> bool {
    event.keystroke.key == "space" && !event.keystroke.modifiers.modified()
}

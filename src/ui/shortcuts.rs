//! Adapt GPUI keyboard events without interpreting text or native key sequences.
pub(super) fn chord(event: &gpui::KeyDownEvent) -> Option<String> {
    let stroke = &event.keystroke;
    let modifiers = stroke.modifiers;
    if event.prefer_character_input || modifiers.alt || modifiers.platform || modifiers.function {
        return None;
    }
    if stroke.key == "escape" && !modifiers.modified() {
        return Some("escape".into());
    }
    if !modifiers.control {
        return None;
    }
    let bytes = stroke.key.as_bytes();
    if bytes.len() != 1
        || !(bytes[0].is_ascii_lowercase()
            || (!modifiers.shift && (bytes[0].is_ascii_digit() || bytes[0] == b',')))
    {
        return None;
    }
    Some(format!(
        "ctrl+{}{}",
        if modifiers.shift { "shift+" } else { "" },
        stroke.key
    ))
}

//! Persisted, renderer-independent command IDs and scoped single-stroke bindings.
use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize};

#[cfg(any(windows, test))]
use crate::app::{NavigationState, Operation};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Command {
    OpenFiles,
    Settings,
    OpenQueue,
    Back,
    AudioMix,
    Upscale,
    Remux,
    AudioExtract,
    FrameCapture,
    Start,
    StopAfterCurrent,
    PreviousFrame,
    NextFrame,
    PreviousFrames,
    NextFrames,
    PlayPause,
    CopyFrame,
}

const HOME: u8 = 1;
const SOURCE: u8 = 2;
const FRAME: u8 = 4;
const QUEUE: u8 = 16;
const SETTINGS: u8 = 32;
const EDIT: u8 = 64;

impl Command {
    pub(crate) const ALL: [Self; 17] = [
        Self::OpenFiles,
        Self::Settings,
        Self::OpenQueue,
        Self::Back,
        Self::AudioMix,
        Self::Upscale,
        Self::Remux,
        Self::AudioExtract,
        Self::FrameCapture,
        Self::Start,
        Self::StopAfterCurrent,
        Self::PreviousFrame,
        Self::NextFrame,
        Self::PreviousFrames,
        Self::NextFrames,
        Self::PlayPause,
        Self::CopyFrame,
    ];

    const fn scopes(self) -> u8 {
        match self {
            Self::OpenFiles => HOME | SOURCE | FRAME | QUEUE,
            Self::Settings => HOME | SOURCE | FRAME | QUEUE | SETTINGS,
            Self::OpenQueue => HOME | SOURCE | FRAME,
            Self::Back => QUEUE | SETTINGS | EDIT,
            Self::AudioMix
            | Self::Upscale
            | Self::Remux
            | Self::AudioExtract
            | Self::FrameCapture => SOURCE | FRAME,
            Self::Start => SOURCE | FRAME | QUEUE,
            Self::StopAfterCurrent => QUEUE,
            Self::PreviousFrame
            | Self::NextFrame
            | Self::PreviousFrames
            | Self::NextFrames
            | Self::PlayPause => FRAME,
            Self::CopyFrame => FRAME,
        }
    }

    pub(crate) const fn default_binding(self) -> Option<&'static str> {
        match self {
            Self::Back => Some("escape"),
            Self::OpenFiles => Some("ctrl+o"),
            Self::Settings => Some("ctrl+,"),
            _ => None,
        }
    }

    #[cfg(windows)]
    pub(crate) const fn for_operation(operation: Operation) -> Self {
        match operation {
            Operation::AudioMix => Self::AudioMix,
            Operation::VideoUpscale => Self::Upscale,
            Operation::Remux => Self::Remux,
            Operation::AudioExtract => Self::AudioExtract,
            Operation::FrameCapture => Self::FrameCapture,
        }
    }
}

/// Canonical single-stroke spelling follows GPUI's delivered key identity.
/// In particular, Windows reports shifted punctuation as the resulting symbol
/// (e.g. `ctrl+?`), not as `ctrl+shift+/`. Existing Ctrl bindings stay intact.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BindingError {
    System,
    Navigation,
    Unsupported,
}

pub(crate) fn binding_error(value: &str) -> Option<BindingError> {
    let (control, key) = take_modifier(value, "ctrl+");
    let (alt, key) = take_modifier(key, "alt+");
    let (shift, key) = take_modifier(key, "shift+");
    let (platform, key) = take_modifier(key, "win+");
    let (function, key) = take_modifier(key, "fn+");
    if platform
        || (alt && matches!(key, "f4" | "space" | "tab" | "escape"))
        || (control && alt && key == "delete")
        || (control && !alt && key == "escape")
        || (shift && !control && !alt && key == "f10")
        || key == "menu"
    {
        return Some(BindingError::System);
    }
    if !control && !alt && !shift && key == "escape"
        || !control && !alt && matches!(key, "tab" | "enter")
    {
        return Some(BindingError::Navigation);
    }
    let mut chars = key.chars();
    let single = chars.next().is_some_and(|ch| {
        chars.next().is_none()
            && !ch.is_control()
            && !ch.is_whitespace()
            && !ch.is_ascii_uppercase()
            && !(shift && (ch.is_ascii_digit() || ch.is_ascii_punctuation()))
    });
    let named = matches!(
        key,
        "space"
            | "backspace"
            | "enter"
            | "tab"
            | "up"
            | "down"
            | "left"
            | "right"
            | "home"
            | "end"
            | "pageup"
            | "pagedown"
            | "back"
            | "forward"
            | "escape"
            | "insert"
            | "delete"
    ) || key.strip_prefix('f').is_some_and(|n| {
        !n.starts_with('0')
            && n.bytes().all(|byte| byte.is_ascii_digit())
            && n.parse::<u8>().is_ok_and(|n| (1..=24).contains(&n))
    });
    if function || !(single || named) {
        return Some(BindingError::Unsupported);
    }
    None
}

fn take_modifier<'a>(value: &'a str, prefix: &str) -> (bool, &'a str) {
    value
        .strip_prefix(prefix)
        .map_or((false, value), |rest| (true, rest))
}

fn valid_binding(command: Command, value: &str) -> bool {
    if command == Command::Back {
        value == "escape"
    } else {
        binding_error(value).is_none()
    }
}

/// Overrides only; absent keys inherit defaults, null explicitly unbinds an
/// optional command. The registry never contains overlapping active bindings.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub(crate) struct ShortcutPreferences(BTreeMap<Command, Option<String>>);

impl ShortcutPreferences {
    pub(crate) fn is_default(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn binding(&self, command: Command) -> Option<&str> {
        match self.0.get(&command) {
            Some(value) => value.as_deref(),
            None => command.default_binding(),
        }
    }

    fn try_assign(&mut self, command: Command, value: Option<String>) -> bool {
        if value
            .as_deref()
            .is_some_and(|value| !valid_binding(command, value))
            || (command == Command::Back && value.is_none())
        {
            return false;
        }
        if value
            .as_deref()
            .is_some_and(|value| !self.conflicts(command, value).is_empty())
        {
            return false;
        }
        if value.as_deref() == command.default_binding() {
            self.0.remove(&command);
        } else {
            self.0.insert(command, value);
        }
        true
    }

    fn conflicts(&self, command: Command, value: &str) -> Vec<Command> {
        Command::ALL
            .into_iter()
            .filter(|other| {
                *other != command
                    && other.scopes() & command.scopes() != 0
                    && self.binding(*other) == Some(value)
            })
            .collect()
    }

    /// Preview an edit without changing any binding. A replacement must be
    /// explicitly confirmed with the exact conflicting commands displayed.
    #[cfg(any(windows, test))]
    pub(crate) fn assign(
        &mut self,
        command: Command,
        value: Option<String>,
        confirmed: &[Command],
    ) -> Result<(), AssignmentError> {
        if command == Command::Back
            || value
                .as_deref()
                .is_some_and(|value| !valid_binding(command, value))
        {
            return Err(AssignmentError::Invalid);
        }
        let conflicts = value
            .as_deref()
            .map_or_else(Vec::new, |value| self.conflicts(command, value));
        if conflicts != confirmed {
            return Err(AssignmentError::Conflict(conflicts));
        }
        let mut next = self.clone();
        for other in conflicts {
            if !next.try_assign(other, None) {
                return Err(AssignmentError::Invalid);
            }
        }
        if !next.try_assign(command, value) {
            return Err(AssignmentError::Invalid);
        }
        *self = next;
        Ok(())
    }

    #[cfg(any(windows, test))]
    pub(crate) fn resolve(&self, route: NavigationState, chord: &str) -> Option<Command> {
        let scope = match route {
            NavigationState::NoSource => HOME,
            NavigationState::SourceWorkspace {
                active_operation: Operation::FrameCapture,
            } => FRAME,
            NavigationState::SourceWorkspace { .. } => SOURCE,
            NavigationState::BatchSetup | NavigationState::QueueEdit { .. } => return None,
            NavigationState::Queue { .. } => QUEUE,
            NavigationState::Settings { .. } => SETTINGS,
            NavigationState::BatchEdit => EDIT,
        };
        Command::ALL
            .into_iter()
            .find(|command| command.scopes() & scope != 0 && self.binding(*command) == Some(chord))
    }
}

#[cfg(any(windows, test))]
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum AssignmentError {
    Invalid,
    Conflict(Vec<Command>),
}

impl<'de> Deserialize<'de> for ShortcutPreferences {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = serde_json::Value::deserialize(deserializer)?;
        let mut result = Self::default();
        let Some(object) = raw.as_object() else {
            return Ok(result);
        };
        // Validate entries individually, then release all explicitly moved
        // defaults before assigning replacements. A valid saved configuration
        // (including swapped defaults) must round-trip independent of map order.
        let mut overrides = BTreeMap::new();
        for (key, value) in object {
            let Ok(command) =
                serde_json::from_value::<Command>(serde_json::Value::String(key.clone()))
            else {
                continue;
            };
            let binding = if value.is_null() && command != Command::Back {
                None
            } else if let Some(value) = value.as_str().filter(|value| valid_binding(command, value))
            {
                Some(value.to_owned())
            } else {
                continue;
            };
            if command == Command::Start {
                continue;
            }
            if binding.as_deref() != command.default_binding() {
                overrides.insert(command, binding);
                result.try_assign(command, None);
            }
        }
        // Stable command order breaks malformed conflicts. Preserve an
        // available default for rejected overrides; otherwise leave unbound.
        for (command, binding) in overrides {
            if !result.try_assign(command, binding) {
                result.try_assign(command, command.default_binding().map(str::to_owned));
            }
        }
        // Start now spans the former source and queue scopes. Keep unrelated
        // bindings first, and never turn an enqueue-only shortcut into execution.
        // An explicit new key (including null) takes precedence over legacy keys.
        let key = if object.contains_key("start") {
            "start"
        } else if object.contains_key("start_queue") {
            "start_queue"
        } else {
            "process_now"
        };
        if let Some(binding) = object.get(key).and_then(serde_json::Value::as_str) {
            result.try_assign(Command::Start, Some(binding.to_owned()));
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{SettingsOrigin, ShellOrigin};

    #[test]
    fn defaults_and_scopes_preserve_escape_and_add_safe_navigation_chords() {
        let prefs = ShortcutPreferences::default();
        let settings = NavigationState::Settings {
            origin: SettingsOrigin::Shell(ShellOrigin::NoSource),
        };
        assert_eq!(prefs.resolve(NavigationState::NoSource, "escape"), None);
        assert_eq!(prefs.resolve(settings, "escape"), Some(Command::Back));
        assert_eq!(prefs.resolve(settings, "ctrl+,"), Some(Command::Settings));
        assert_eq!(prefs.resolve(settings, "ctrl+o"), None);
        assert_eq!(
            prefs.resolve(NavigationState::NoSource, "ctrl+o"),
            Some(Command::OpenFiles)
        );
    }

    #[test]
    fn persistence_rejects_conflicts_and_reserved_keys_without_losing_other_overrides() {
        let prefs: ShortcutPreferences = serde_json::from_value(serde_json::json!({
            "open_files": null, "open_queue": "ctrl+o", "process_now": "alt+f4",
            "back": null, "next_frame": "ctrl+2",
            "unknown": "ctrl+b", "settings": false
        }))
        .unwrap();
        let source = NavigationState::SourceWorkspace {
            active_operation: Operation::Remux,
        };
        let frame = NavigationState::SourceWorkspace {
            active_operation: Operation::FrameCapture,
        };
        assert_eq!(prefs.binding(Command::Back), Some("escape"));
        assert_eq!(prefs.binding(Command::Start), None);
        assert_eq!(prefs.binding(Command::Settings), Some("ctrl+,"));
        assert_eq!(
            prefs.resolve(NavigationState::NoSource, "ctrl+o"),
            Some(Command::OpenQueue)
        );
        assert_eq!(prefs.resolve(source, "ctrl+2"), None);
        assert_eq!(prefs.resolve(frame, "ctrl+2"), Some(Command::NextFrame));
        let restored: ShortcutPreferences =
            serde_json::from_str(&serde_json::to_string(&prefs).unwrap()).unwrap();
        assert_eq!(restored, prefs);
    }

    #[test]
    fn legacy_start_migration_preserves_unrelated_bindings_and_never_promotes_enqueue_only() {
        let prefs: ShortcutPreferences = serde_json::from_value(serde_json::json!({
            "start_queue": "ctrl+r", "process_now": "ctrl+p", "add_to_queue": "ctrl+j",
            "remux": "ctrl+r", "next_frame": "ctrl+n"
        }))
        .unwrap();
        let source = NavigationState::SourceWorkspace {
            active_operation: Operation::Remux,
        };
        let queue = NavigationState::Queue {
            origin: ShellOrigin::NoSource,
        };
        assert_eq!(prefs.resolve(source, "ctrl+r"), Some(Command::Remux));
        assert_eq!(prefs.resolve(source, "ctrl+p"), None);
        assert_eq!(prefs.resolve(queue, "ctrl+p"), None);
        assert_eq!(prefs.resolve(source, "ctrl+j"), None);
        assert_eq!(prefs.binding(Command::NextFrame), Some("ctrl+n"));
        let serialized = serde_json::to_value(&prefs).unwrap();
        assert!(serialized.get("start").is_none() || serialized["start"].is_null());
        for key in ["process_now", "start_queue", "add_to_queue"] {
            assert!(serialized.get(key).is_none());
        }
        assert_eq!(
            serde_json::from_value::<ShortcutPreferences>(serialized).unwrap(),
            prefs
        );
        for value in [
            serde_json::json!({"add_to_queue": "ctrl+j"}),
            serde_json::json!({"start": null, "start_queue": "ctrl+s"}),
            serde_json::json!({"start_queue": null, "process_now": "ctrl+p"}),
        ] {
            let prefs: ShortcutPreferences = serde_json::from_value(value).unwrap();
            assert_eq!(prefs.binding(Command::Start), None);
        }
        for (value, expected) in [
            (
                serde_json::json!({"start_queue": "ctrl+s", "process_now": "ctrl+p"}),
                "ctrl+s",
            ),
            (serde_json::json!({"process_now": "ctrl+p"}), "ctrl+p"),
        ] {
            let migrated: ShortcutPreferences = serde_json::from_value(value).unwrap();
            assert_eq!(migrated.resolve(source, expected), Some(Command::Start));
            assert_eq!(migrated.resolve(queue, expected), Some(Command::Start));
            assert_eq!(migrated.resolve(NavigationState::BatchEdit, expected), None);
        }
        let prefs: ShortcutPreferences = serde_json::from_value(serde_json::json!({"start": "ctrl+t", "start_queue": "ctrl+s", "process_now": "ctrl+p"})).unwrap();
        assert_eq!(prefs.binding(Command::Start), Some("ctrl+t"));
    }

    #[test]
    fn swapped_defaults_and_malformed_conflicts_have_stable_round_trips() {
        let prefs: ShortcutPreferences = serde_json::from_value(serde_json::json!({
            "open_files": "ctrl+,", "settings": "ctrl+o", "open_queue": "ctrl+,"
        }))
        .unwrap();
        assert_eq!(prefs.binding(Command::OpenFiles), Some("ctrl+,"));
        assert_eq!(prefs.binding(Command::Settings), Some("ctrl+o"));
        assert_eq!(prefs.binding(Command::OpenQueue), None);
        let restored: ShortcutPreferences =
            serde_json::from_str(&serde_json::to_string(&prefs).unwrap()).unwrap();
        assert_eq!(restored, prefs);
    }

    #[test]
    fn settings_file_round_trip_and_appearance_reset_preserve_shortcuts() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let mut settings: super::super::AppSettings = serde_json::from_value(serde_json::json!({
            "font_size": 18,
            "shortcuts": {"open_queue": "ctrl+q", "open_files": null, "next_frame": "ctrl+shift+n"}
        }))
        .unwrap();
        let before = settings.shortcuts.clone();
        settings.save(&path).unwrap();
        let (restored, error) = super::super::AppSettings::load(&path);
        assert!(error.is_none());
        assert_eq!(restored, settings);
        settings.reset_appearance();
        assert_eq!(settings.shortcuts, before);
        let malformed: super::super::AppSettings =
            serde_json::from_value(serde_json::json!({"font_size": 18, "shortcuts": 1})).unwrap();
        assert_eq!(malformed.shortcuts, ShortcutPreferences::default());
        assert_eq!(serde_json::to_value(malformed).unwrap()["font_size"], 18);
    }

    #[test]
    fn disjoint_scopes_can_share_a_binding_but_overlapping_scopes_cannot() {
        let mut prefs = ShortcutPreferences::default();
        assert!(prefs.try_assign(Command::StopAfterCurrent, Some("ctrl+r".into())));
        assert!(prefs.try_assign(Command::Remux, Some("ctrl+r".into())));
        assert!(!prefs.try_assign(Command::Start, Some("ctrl+r".into())));
        assert!(!prefs.try_assign(Command::NextFrame, Some("ctrl+r".into())));
        assert!(!prefs.try_assign(Command::Back, Some("ctrl+r".into())));
        assert!(!prefs.try_assign(Command::CopyFrame, Some("alt+f4".into())));
        assert!(!prefs.try_assign(Command::CopyFrame, Some("ctrl+shift+2".into())));
        assert!(prefs.try_assign(Command::CopyFrame, Some("ctrl+shift+n".into())));
    }

    #[test]
    fn broader_bindings_are_scoped_and_survive_persistence() {
        let mut prefs = ShortcutPreferences::default();
        for (command, key) in [
            (Command::PreviousFrame, "left"),
            (Command::NextFrame, "right"),
            (Command::PreviousFrames, "shift+left"),
            (Command::NextFrames, "ctrl+alt+right"),
            (Command::PlayPause, "space"),
            (Command::CopyFrame, "ctrl+c"),
            (Command::OpenQueue, "f8"),
            (Command::Remux, "r"),
            (Command::Upscale, "ctrl+?"),
            (Command::AudioMix, "ctrl++"),
            (Command::AudioExtract, "alt+m"),
        ] {
            prefs.assign(command, Some(key.into()), &[]).unwrap();
        }
        let frame = NavigationState::SourceWorkspace {
            active_operation: Operation::FrameCapture,
        };
        assert_eq!(prefs.resolve(frame, "space"), Some(Command::PlayPause));
        assert_eq!(prefs.resolve(frame, "left"), Some(Command::PreviousFrame));
        assert_eq!(prefs.resolve(NavigationState::NoSource, "space"), None);
        assert_eq!(
            prefs.resolve(NavigationState::NoSource, "f8"),
            Some(Command::OpenQueue)
        );
        let restored: ShortcutPreferences =
            serde_json::from_str(&serde_json::to_string(&prefs).unwrap()).unwrap();
        assert_eq!(restored, prefs);
    }

    #[test]
    fn reserved_and_malformed_strokes_cannot_be_assigned() {
        for key in [
            "alt+f4",
            "alt+space",
            "alt+tab",
            "win+r",
            "ctrl+escape",
            "ctrl+shift+escape",
            "ctrl+alt+delete",
            "shift+f10",
            "menu",
        ] {
            assert_eq!(binding_error(key), Some(BindingError::System), "{key}");
        }
        for key in ["escape", "tab", "shift+tab", "enter", "shift+enter"] {
            assert_eq!(binding_error(key), Some(BindingError::Navigation), "{key}");
        }
        for key in [
            "",
            "ctrl+",
            "ctrl+ctrl+a",
            "alt+ctrl+a",
            "ctrl+shift+2",
            "ctrl+shift+/",
            "f0",
            "f25",
            "f01",
            "f+1",
            "ctrl+a b",
        ] {
            assert_eq!(binding_error(key), Some(BindingError::Unsupported), "{key}");
        }
    }

    #[test]
    fn reassignment_requires_explicit_confirmation_and_clears_only_conflicting_scopes() {
        let mut prefs = ShortcutPreferences::default();
        prefs
            .assign(Command::Remux, Some("ctrl+r".into()), &[])
            .unwrap();
        prefs
            .assign(Command::StopAfterCurrent, Some("ctrl+r".into()), &[])
            .unwrap();
        let before = prefs.clone();
        assert_eq!(
            prefs.assign(Command::Settings, Some("ctrl+r".into()), &[]),
            Err(AssignmentError::Conflict(vec![
                Command::Remux,
                Command::StopAfterCurrent
            ]))
        );
        assert_eq!(prefs, before);
        assert!(
            prefs
                .assign(Command::Settings, Some("ctrl+r".into()), &[Command::Remux])
                .is_err()
        );
        assert_eq!(prefs, before);
        prefs
            .assign(
                Command::Settings,
                Some("ctrl+r".into()),
                &[Command::Remux, Command::StopAfterCurrent],
            )
            .unwrap();
        assert_eq!(prefs.binding(Command::Remux), None);
        assert_eq!(prefs.binding(Command::StopAfterCurrent), None);
        assert_eq!(prefs.binding(Command::Settings), Some("ctrl+r"));
        assert_eq!(prefs.binding(Command::OpenFiles), Some("ctrl+o"));
        assert_eq!(
            serde_json::from_str::<ShortcutPreferences>(&serde_json::to_string(&prefs).unwrap())
                .unwrap(),
            prefs
        );
    }

    #[test]
    fn resetting_a_default_checks_conflicts_and_back_cannot_be_changed() {
        let mut prefs = ShortcutPreferences::default();
        prefs.assign(Command::OpenFiles, None, &[]).unwrap();
        prefs
            .assign(Command::OpenQueue, Some("ctrl+o".into()), &[])
            .unwrap();
        assert_eq!(
            prefs.assign(
                Command::OpenFiles,
                Command::OpenFiles.default_binding().map(str::to_owned),
                &[]
            ),
            Err(AssignmentError::Conflict(vec![Command::OpenQueue]))
        );
        assert_eq!(prefs.binding(Command::OpenFiles), None);
        prefs
            .assign(
                Command::OpenFiles,
                Command::OpenFiles.default_binding().map(str::to_owned),
                &[Command::OpenQueue],
            )
            .unwrap();
        assert_eq!(prefs, ShortcutPreferences::default());
        assert_eq!(
            prefs.assign(Command::Back, None, &[]),
            Err(AssignmentError::Invalid)
        );
        assert_eq!(prefs.binding(Command::Back), Some("escape"));
    }
}

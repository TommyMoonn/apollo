//! Versioned local theme definitions and retained, polarity-specific resolution.
//! Catalog operations occur at explicit lifecycle boundaries, never during rendering.

use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Deserializer, de};

use app_core::settings::{
    AppSettings, BUILTIN_THEME_ID, ThemePolarity, ThemePreference, valid_theme_id,
};

use super::{Palette, composite, contrast, luminance, mix_rgb};

pub mod work;

const MAX_THEME_BYTES: usize = 64 * 1024;

// Explicit manifest: the assets are compiled into both portable and installed builds.
macro_rules! bundled_themes {
    ($(($family:literal, $variant:literal)),+ $(,)?) => {
        &[$((
            concat!($family, "-", $variant),
            include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/themes/", $family, "/", $variant, ".json")),
        )),+]
    };
}

const BUNDLED_THEMES: &[(&str, &[u8])] = bundled_themes![
    ("gruvbox", "dark"),
    ("gruvbox", "light"),
    ("catppuccin", "mocha"),
    ("catppuccin", "macchiato"),
    ("catppuccin", "frappe"),
    ("catppuccin", "latte"),
    ("kanagawa", "dragon"),
    ("kanagawa", "lotus"),
    ("rose-pine", "main"),
    ("rose-pine", "dawn"),
    ("nord", "dark"),
    ("nord", "light"),
];

fn reserved_theme_id(id: &str) -> bool {
    id == BUILTIN_THEME_ID || BUNDLED_THEMES.iter().any(|(bundled, _)| *bundled == id)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ColorRole {
    Background,
    Foreground,
    SecondaryForeground,
    FaintForeground,
    DisabledForeground,
    ControlSurface,
    ControlHover,
    ControlPressed,
    Popover,
    Accent,
    AccentForeground,
    AccentHover,
    AccentPressed,
    Progress,
    Track,
    Border,
    Separator,
    CaptionSeparator,
    Selection,
    Hover,
    Pressed,
    DestructiveBorder,
    StatusPositive,
    StatusNegative,
    StatusPending,
    ModalScrim,
}

#[derive(Clone, Copy, Debug)]
struct Rgb(u32);

impl<'de> Deserialize<'de> for Rgb {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        if value.len() != 7
            || !value.starts_with('#')
            || !value.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit)
        {
            return Err(de::Error::custom("expected a color in #RRGGBB format"));
        }
        u32::from_str_radix(&value[1..], 16)
            .map(|rgb| Self(rgb << 8))
            .map_err(de::Error::custom)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ThemeDocument {
    version: u32,
    id: String,
    name: String,
    #[serde(default)]
    author: Option<String>,
    variants: Variants,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Variants {
    dark: Option<Variant>,
    light: Option<Variant>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Variant {
    base: ThemePolarity,
    #[serde(default)]
    colors: BTreeMap<ColorRole, Rgb>,
}

fn valid_label(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 128 && !value.chars().any(char::is_control)
}

impl ThemeDocument {
    fn parse(bytes: &[u8], requested: &str) -> Result<Self, String> {
        if bytes.len() > MAX_THEME_BYTES {
            return Err("Theme file exceeds 64 KiB.".into());
        }
        let theme: Self = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
        theme.validate(requested)
    }

    fn validate(self, requested: &str) -> Result<Self, String> {
        let theme = self;
        if theme.version != 1 {
            return Err("Unsupported theme schema version.".into());
        }
        if !valid_theme_id(&theme.id) || theme.id == BUILTIN_THEME_ID || theme.id != requested {
            return Err("Theme ID is invalid, reserved, or does not match its filename.".into());
        }
        if !valid_label(&theme.name)
            || theme
                .author
                .as_deref()
                .is_some_and(|author| !valid_label(author))
        {
            return Err("Theme name or author is invalid.".into());
        }
        if theme.variants.dark.is_none() && theme.variants.light.is_none() {
            return Err("A theme must contain at least one variant.".into());
        }
        for (polarity, variant) in [
            (ThemePolarity::Dark, &theme.variants.dark),
            (ThemePolarity::Light, &theme.variants.light),
        ] {
            if let Some(variant) = variant {
                if variant.base != polarity {
                    return Err("Variant base must match its dark or light slot.".into());
                }
                variant.palette()?;
            }
        }
        Ok(theme)
    }

    fn palette(&self, polarity: ThemePolarity) -> Result<Palette, String> {
        match polarity {
            ThemePolarity::Dark => self.variants.dark.as_ref(),
            ThemePolarity::Light => self.variants.light.as_ref(),
        }
        .ok_or_else(|| "Theme does not provide the requested variant.".to_owned())?
        .palette()
    }
}

impl Variant {
    fn palette(&self) -> Result<Palette, String> {
        let mut palette = Palette::builtin(self.base);
        for (&role, &rgb) in &self.colors {
            let target = match role {
                ColorRole::Background => &mut palette.background,
                ColorRole::Foreground => &mut palette.foreground,
                ColorRole::SecondaryForeground => &mut palette.secondary,
                ColorRole::FaintForeground => &mut palette.faint,
                ColorRole::DisabledForeground => &mut palette.disabled,
                ColorRole::ControlSurface => &mut palette.control,
                ColorRole::ControlHover => &mut palette.control_hover,
                ColorRole::ControlPressed => &mut palette.control_pressed,
                ColorRole::Popover => &mut palette.popover,
                ColorRole::Accent => &mut palette.primary,
                ColorRole::AccentForeground => &mut palette.primary_foreground,
                ColorRole::AccentHover => &mut palette.primary_hover,
                ColorRole::AccentPressed => &mut palette.primary_pressed,
                ColorRole::Progress => &mut palette.progress,
                ColorRole::Track => &mut palette.track,
                ColorRole::Border => &mut palette.border,
                ColorRole::Separator => &mut palette.separator,
                ColorRole::CaptionSeparator => &mut palette.caption_separator,
                ColorRole::Selection => &mut palette.selection,
                ColorRole::Hover => &mut palette.hover,
                ColorRole::Pressed => &mut palette.pressed,
                ColorRole::DestructiveBorder => &mut palette.destructive_border,
                ColorRole::StatusPositive => &mut palette.status_positive,
                ColorRole::StatusNegative => &mut palette.status_negative,
                ColorRole::StatusPending => &mut palette.status_pending,
                ColorRole::ModalScrim => &mut palette.modal_scrim,
            };
            // Explicit text and filled surface colors are opaque. Overlay roles
            // retain the built-in semantic alpha rather than accepting arbitrary alpha.
            let alpha = match role {
                ColorRole::Track
                | ColorRole::Border
                | ColorRole::Separator
                | ColorRole::CaptionSeparator
                | ColorRole::Selection
                | ColorRole::Hover
                | ColorRole::Pressed
                | ColorRole::ModalScrim => *target & 255,
                _ => 255,
            };
            *target = rgb.0 | alpha;
        }
        // Filled action states follow a custom accent rather than flashing the old one.
        if self.colors.contains_key(&ColorRole::Accent) {
            if !self.colors.contains_key(&ColorRole::AccentHover) {
                palette.primary_hover = mix_rgb(palette.primary, palette.background, 0.11);
            }
            if !self.colors.contains_key(&ColorRole::AccentPressed) {
                palette.primary_pressed = mix_rgb(palette.primary, palette.background, 0.20);
            }
        }
        // A custom control fill needs coherent filled hover/pressed states. Quiet
        // overlays still use their own inherited roles. Explicit RGB overrides win.
        if self.colors.contains_key(&ColorRole::ControlSurface) {
            if !self.colors.contains_key(&ColorRole::ControlHover) {
                palette.control_hover = mix_rgb(palette.control, palette.foreground, 0.06);
            }
            if !self.colors.contains_key(&ColorRole::ControlPressed) {
                palette.control_pressed = mix_rgb(palette.control, palette.foreground, 0.12);
            }
        }
        validate_palette(palette)?;
        Ok(palette)
    }
}

/// Require readable essential text/action pairs on opaque app surfaces. Desktop
/// glass is compositor-dependent and cannot offer a universal contrast guarantee.
fn validate_palette(palette: Palette) -> Result<(), String> {
    let light = luminance(palette.background) > luminance(palette.foreground);
    if light != (palette.polarity == ThemePolarity::Light) {
        return Err("Foreground and background do not match the variant polarity.".into());
    }
    for surface in [palette.background, palette.control, palette.popover] {
        if contrast(palette.foreground, composite(palette.selection, surface)) < 4.5 {
            return Err("Selected text requires 4.5:1 contrast.".into());
        }
        for overlay in [0, palette.hover(), palette.pressed()] {
            let surface = composite(overlay, surface);
            if contrast(palette.foreground, surface) < 4.5
                || contrast(palette.secondary(), surface) < 4.5
            {
                return Err(
                    "Primary and secondary text require 4.5:1 contrast on normal surfaces.".into(),
                );
            }
        }
        for fill in [
            palette.primary,
            palette.primary_hover(),
            palette.primary_pressed(),
        ] {
            if contrast(palette.primary_foreground, composite(fill, surface)) < 4.5 {
                return Err(
                    "Primary action text requires 4.5:1 contrast in every action state.".into(),
                );
            }
        }
    }
    for fill in [palette.control_hover(), palette.control_pressed()] {
        let surface = composite(fill, palette.background);
        if contrast(palette.foreground, surface) < 4.5 {
            return Err("Control text requires 4.5:1 contrast on interaction surfaces.".into());
        }
    }
    for ink in [
        palette.progress,
        palette.status_positive,
        palette.status_negative,
        palette.status_pending,
    ] {
        if contrast(ink, palette.background) < 3. {
            return Err(
                "Progress and status indicators require 3:1 contrast on the background.".into(),
            );
        }
    }
    Ok(())
}

#[derive(Clone)]
pub struct ResolvedTheme {
    pub palette: Palette,
    pub warning: Option<String>,
}

#[derive(Clone)]
pub struct ThemeEntry {
    pub id: String,
    pub name: String,
    dark: Option<Palette>,
    light: Option<Palette>,
    bytes: Option<Vec<u8>>,
}

impl ThemeEntry {
    pub fn is_bundled(&self) -> bool {
        self.bytes.is_none()
    }

    pub fn palette(&self, polarity: ThemePolarity) -> Option<Palette> {
        match polarity {
            ThemePolarity::Dark => self.dark,
            ThemePolarity::Light => self.light,
        }
    }

    fn from_bytes(bytes: Vec<u8>, expected: Option<&str>) -> Result<Self, String> {
        let document = if let Some(id) = expected {
            ThemeDocument::parse(&bytes, id)?
        } else {
            let document: ThemeDocument =
                serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
            let id = document.id.clone();
            document.validate(&id)?
        };
        Ok(Self {
            dark: document
                .variants
                .dark
                .as_ref()
                .map(|_| document.palette(ThemePolarity::Dark))
                .transpose()?,
            light: document
                .variants
                .light
                .as_ref()
                .map(|_| document.palette(ThemePolarity::Light))
                .transpose()?,
            id: document.id,
            name: document.name,
            bytes: Some(bytes),
        })
    }
}

fn read_theme(path: &Path) -> Result<Vec<u8>, String> {
    if !fs::symlink_metadata(path)
        .map_err(|e| e.to_string())?
        .file_type()
        .is_file()
    {
        return Err("Theme must be a regular file.".into());
    }
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(|e| e.to_string())?
        .take((MAX_THEME_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > MAX_THEME_BYTES {
        return Err("Theme file exceeds 64 KiB.".into());
    }
    Ok(bytes)
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or("Destination has no directory.")?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    temporary
        .write_all(bytes)
        .and_then(|()| temporary.as_file().sync_all())
        .map_err(|e| e.to_string())?;
    temporary
        .persist_noclobber(path)
        .map_err(|e| format!("Could not create theme file without overwriting: {e}"))?;
    Ok(())
}

/// Catalog and effective palettes are retained together. Changing System appearance
/// or selecting an installed variant never reads disk.
#[derive(Clone)]
pub struct ResolvedThemes {
    entries: Vec<ThemeEntry>,
    pub warnings: Vec<String>,
    directory: Option<PathBuf>,
    dark: ResolvedTheme,
    light: ResolvedTheme,
}

impl ResolvedThemes {
    pub fn load(settings: &AppSettings, settings_path: Option<&Path>) -> Self {
        Self::load_catalog(settings, settings_path, false)
    }

    /// Resolve both saved slots before the window is shown. Unselected gallery
    /// entries are not needed until Settings is opened.
    pub fn load_selected(settings: &AppSettings, settings_path: Option<&Path>) -> Self {
        Self::load_catalog(settings, settings_path, true)
    }

    fn load_catalog(
        settings: &AppSettings,
        settings_path: Option<&Path>,
        selected_only: bool,
    ) -> Self {
        let selected = [
            settings.theme_id(ThemePolarity::Dark),
            settings.theme_id(ThemePolarity::Light),
        ];
        let directory = settings_path
            .and_then(Path::parent)
            .map(|path| path.join("themes"));
        let builtin = ThemeEntry {
            id: BUILTIN_THEME_ID.into(),
            name: "Apollo".into(),
            dark: Some(Palette::DARK),
            light: Some(Palette::LIGHT),
            bytes: None,
        };
        let mut entries = vec![builtin];
        let mut warnings = Vec::new();
        for &(id, bytes) in BUNDLED_THEMES {
            if selected_only && !selected.contains(&id) {
                continue;
            }
            match ThemeEntry::from_bytes(bytes.to_vec(), Some(id)) {
                Ok(mut entry) => {
                    entry.bytes = None;
                    entries.push(entry);
                }
                Err(error) => warnings.push(format!("Bundled theme '{id}': {error}")),
            }
        }
        if let Some(directory) = &directory
            && (!selected_only || selected.iter().any(|id| !reserved_theme_id(id)))
        {
            match fs::read_dir(directory) {
                Ok(files) => {
                    for file in files {
                        let file = match file {
                            Ok(file) => file,
                            Err(error) => {
                                warnings.push(error.to_string());
                                continue;
                            }
                        };
                        let path = file.path();
                        if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
                            continue;
                        }
                        if selected_only
                            && !path
                                .file_stem()
                                .and_then(|id| id.to_str())
                                .is_some_and(|id| selected.contains(&id) && !reserved_theme_id(id))
                        {
                            continue;
                        }
                        let result = path
                            .file_stem()
                            .and_then(|id| id.to_str())
                            .filter(|id| valid_theme_id(id) && !reserved_theme_id(id))
                            .ok_or_else(|| "Invalid or reserved filename.".to_owned())
                            .and_then(|id| ThemeEntry::from_bytes(read_theme(&path)?, Some(id)));
                        match result {
                            Ok(entry) => entries.push(entry),
                            Err(error) => warnings.push(format!(
                                "{}: {error}",
                                path.file_name().unwrap_or_default().to_string_lossy()
                            )),
                        }
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => warnings.push(format!("Could not read themes folder: {error}")),
            }
        }
        entries[1..].sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then_with(|| a.id.cmp(&b.id))
        });
        let dark = Self::resolve(
            &entries,
            settings.theme_id(ThemePolarity::Dark),
            ThemePolarity::Dark,
        );
        let light = Self::resolve(
            &entries,
            settings.theme_id(ThemePolarity::Light),
            ThemePolarity::Light,
        );
        Self {
            entries,
            warnings,
            directory,
            dark,
            light,
        }
    }

    fn resolve(entries: &[ThemeEntry], id: &str, polarity: ThemePolarity) -> ResolvedTheme {
        match entries
            .iter()
            .find(|entry| entry.id == id)
            .and_then(|entry| entry.palette(polarity))
        {
            Some(palette) => ResolvedTheme {
                palette,
                warning: None,
            },
            None => ResolvedTheme {
                palette: Palette::builtin(polarity),
                warning: Some(format!(
                    "Theme '{id}' or its requested variant is unavailable. The built-in theme is in use. Restore the theme file and reload, or choose another theme."
                )),
            },
        }
    }

    pub fn entries(&self) -> &[ThemeEntry] {
        &self.entries
    }

    pub fn select(
        &mut self,
        settings: &mut AppSettings,
        id: &str,
        polarity: ThemePolarity,
    ) -> bool {
        if !self
            .entries
            .iter()
            .any(|entry| entry.id == id && entry.palette(polarity).is_some())
        {
            return false;
        }
        settings.set_theme_id(polarity, id);
        if settings.theme() != ThemePreference::System {
            settings.set_theme(match polarity {
                ThemePolarity::Dark => ThemePreference::Dark,
                ThemePolarity::Light => ThemePreference::Light,
            });
        }
        let resolved = Self::resolve(&self.entries, id, polarity);
        match polarity {
            ThemePolarity::Dark => self.dark = resolved,
            ThemePolarity::Light => self.light = resolved,
        }
        true
    }

    pub fn ensure_directory(&self) -> Result<&Path, String> {
        let directory = self
            .directory
            .as_deref()
            .ok_or("Theme directory is unavailable.")?;
        fs::create_dir_all(directory).map_err(|e| e.to_string())?;
        if !fs::symlink_metadata(directory)
            .map_err(|e| e.to_string())?
            .file_type()
            .is_dir()
        {
            return Err("Themes directory must be a regular directory.".into());
        }
        Ok(directory)
    }

    pub fn import(&self, source: &Path) -> Result<String, String> {
        let entry = ThemeEntry::from_bytes(read_theme(source)?, None)?;
        if reserved_theme_id(&entry.id) {
            return Err("Theme ID belongs to a bundled theme.".into());
        }
        let directory = self.ensure_directory()?;
        write_new(
            &directory.join(format!("{}.json", entry.id)),
            entry.bytes.as_deref().expect("custom bytes"),
        )?;
        Ok(entry.id)
    }

    pub fn export(&self, id: &str, destination: &Path) -> Result<(), String> {
        let bytes = self.custom_bytes(id)?;
        write_new(destination, bytes)
    }

    fn custom_bytes(&self, id: &str) -> Result<&[u8], String> {
        self.entries
            .iter()
            .find(|entry| entry.id == id && !entry.is_bundled())
            .and_then(|entry| entry.bytes.as_deref())
            .ok_or_else(|| "Select an installed custom theme.".into())
    }

    pub fn remove(&self, id: &str) -> Result<(), String> {
        let bytes = self.custom_bytes(id)?;
        let path = self.ensure_directory()?.join(format!("{id}.json"));
        if read_theme(&path)? != bytes {
            return Err("Theme changed on disk. Reload before removing it.".into());
        }
        fs::remove_file(path).map_err(|e| e.to_string())
    }

    pub fn effective(&self, mode: ThemePreference, system_is_light: bool) -> &ResolvedTheme {
        match mode.polarity(system_is_light) {
            ThemePolarity::Dark => &self.dark,
            ThemePolarity::Light => &self.light,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::fs;

    fn example() -> Value {
        json!({"version": 1, "id": "graphite", "name": "Graphite", "variants": {
            "dark": {"base": "dark", "colors": {
                "background": "#181818", "foreground": "#F0F0F0", "secondary_foreground": "#B0B0B0",
                "control_surface": "#242424", "accent": "#E8E8E8", "accent_foreground": "#181818",
                "progress": "#E0B478"
            }},
            "light": {"base": "light", "colors": {"background": "#FFFFFF", "accent": "#18395A"}}
        }})
    }

    fn parse(document: Value) -> Result<ThemeDocument, String> {
        ThemeDocument::parse(&serde_json::to_vec(&document).unwrap(), "graphite")
    }

    #[test]
    fn startup_resolves_saved_slots_without_loading_unselected_catalog_entries() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("settings.json");
        let directory = temp.path().join("themes");
        fs::create_dir(&directory).unwrap();
        fs::write(
            directory.join("graphite.json"),
            serde_json::to_vec(&example()).unwrap(),
        )
        .unwrap();
        fs::write(directory.join("broken.json"), b"invalid").unwrap();
        let mut other = example();
        other["id"] = json!("other");
        fs::write(
            directory.join("other.json"),
            serde_json::to_vec(&other).unwrap(),
        )
        .unwrap();
        let mut settings = AppSettings::default();
        for (dark, light) in [
            (BUILTIN_THEME_ID, BUILTIN_THEME_ID),
            ("graphite", "nord-light"),
            ("missing", "graphite"),
            ("broken", "catppuccin-latte"),
            ("nord-light", "graphite"), // selected theme lacks requested polarity
        ] {
            settings.set_theme_id(ThemePolarity::Dark, dark);
            settings.set_theme_id(ThemePolarity::Light, light);
            let startup = ResolvedThemes::load_selected(&settings, Some(&path));
            let full = ResolvedThemes::load(&settings, Some(&path));
            for system_is_light in [false, true] {
                let initial = startup.effective(ThemePreference::System, system_is_light);
                let loaded = full.effective(ThemePreference::System, system_is_light);
                assert_eq!(initial.palette, loaded.palette);
                assert_eq!(initial.warning, loaded.warning);
            }
            assert!(
                startup
                    .entries()
                    .iter()
                    .all(|entry| [BUILTIN_THEME_ID, dark, light].contains(&entry.id.as_str()))
            );
            assert!(full.entries().iter().any(|entry| entry.id == "other"));
            assert!(
                full.warnings
                    .iter()
                    .any(|warning| warning.contains("broken.json"))
            );
            assert_eq!(
                startup
                    .warnings
                    .iter()
                    .any(|warning| warning.contains("broken.json")),
                dark == "broken"
            );
        }
    }

    #[test]
    fn bundled_themes_are_selectable_without_files_and_cannot_be_overridden() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("settings.json");
        let mut settings = AppSettings::default();
        let mut themes = ResolvedThemes::load(&settings, Some(&path));
        assert!(themes.warnings.is_empty(), "{:?}", themes.warnings);
        assert_eq!(themes.entries().len(), BUNDLED_THEMES.len() + 1);
        assert_eq!(
            themes
                .entries()
                .iter()
                .filter(|entry| entry.dark.is_some())
                .count(),
            8
        );
        assert_eq!(
            themes
                .entries()
                .iter()
                .filter(|entry| entry.light.is_some())
                .count(),
            6
        );
        assert!(themes.entries().iter().all(ThemeEntry::is_bundled));
        for &(id, bytes) in BUNDLED_THEMES {
            let entry = themes
                .entries()
                .iter()
                .find(|entry| entry.id == id)
                .unwrap();
            let polarity = if entry.dark.is_some() {
                ThemePolarity::Dark
            } else {
                ThemePolarity::Light
            };
            let palette = entry.palette(polarity).unwrap();
            let mode = if polarity == ThemePolarity::Dark {
                ThemePreference::Dark
            } else {
                ThemePreference::Light
            };
            assert!(themes.select(&mut settings, id, polarity));
            assert_eq!(settings.theme(), mode);
            assert_eq!(themes.effective(mode, false).palette, palette);
            assert_ne!(palette, Palette::builtin(polarity));
            let source = temp.path().join("download.json");
            fs::write(&source, bytes).unwrap();
            assert!(themes.import(&source).is_err());
            assert!(themes.export(id, &temp.path().join("export.json")).is_err());
            assert!(themes.remove(id).is_err());
        }
        assert!(!temp.path().join("themes").exists());
        // A manually copied file with a reserved ID is ignored, never deleted.
        let (id, bytes) = BUNDLED_THEMES[0];
        let directory = themes.ensure_directory().unwrap();
        let shadow = directory.join(format!("{id}.json"));
        let mut changed: Value = serde_json::from_slice(bytes).unwrap();
        changed["name"] = json!("Shadow");
        fs::write(&shadow, serde_json::to_vec(&changed).unwrap()).unwrap();
        settings.save(&path).unwrap();
        let (loaded, error) = AppSettings::load(&path);
        assert!(error.is_none());
        let reloaded = ResolvedThemes::load(&loaded, Some(&path));
        assert_eq!(reloaded.entries().len(), themes.entries().len());
        assert_eq!(reloaded.warnings.len(), 1);
        assert_eq!(
            reloaded.effective(loaded.theme(), false).palette,
            themes.effective(settings.theme(), false).palette
        );
        assert!(reloaded.remove(id).is_err());
        assert!(shadow.exists());
        assert!(
            !reloaded
                .entries()
                .iter()
                .any(|entry| entry.name == "Shadow")
        );
    }

    #[test]
    fn preview_choices_use_distinct_quiet_layers_in_every_bundled_theme() {
        let themes = ResolvedThemes::load(&AppSettings::default(), None);
        assert!(themes.warnings.is_empty(), "{:?}", themes.warnings);
        for entry in themes.entries() {
            for polarity in [ThemePolarity::Dark, ThemePolarity::Light] {
                let Some(palette) = entry.palette(polarity) else {
                    continue;
                };
                let idle = palette.background;
                let hovered = composite(palette.hover(), idle);
                let idle_sample = composite(palette.preview_sample_fill(), idle);
                let hovered_sample = composite(palette.preview_sample_fill(), hovered);
                let l = luminance;
                let ordered = if polarity == ThemePolarity::Dark {
                    l(idle) < l(hovered) && l(hovered) < l(hovered_sample)
                } else {
                    l(idle) > l(hovered) && l(hovered) > l(hovered_sample)
                };
                assert!(ordered, "{} {polarity:?}: flattened hover layers", entry.id);
                assert_ne!(idle, idle_sample, "{}", entry.id);
                for surface in [idle, hovered, idle_sample, hovered_sample] {
                    assert!(
                        contrast(palette.foreground, surface) >= 4.5,
                        "{} {polarity:?}",
                        entry.id
                    );
                }
            }
        }
    }

    #[test]
    fn theme_catalog_import_select_export_reload_and_remove() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("settings.json");
        let source = temp.path().join("download.json");
        let bytes = serde_json::to_vec(&example()).unwrap();
        fs::write(&source, &bytes).unwrap();
        let mut settings = AppSettings::default();
        let themes = ResolvedThemes::load(&settings, Some(&path));
        assert!(themes.warnings.is_empty());
        assert!(themes.entries().iter().all(ThemeEntry::is_bundled));
        assert_eq!(themes.import(&source).unwrap(), "graphite");
        assert!(themes.import(&source).is_err());
        let mut themes = ResolvedThemes::load(&settings, Some(&path));
        assert!(
            themes
                .entries()
                .iter()
                .any(|entry| entry.id == "graphite" && !entry.is_bundled())
        );
        settings.set_theme(ThemePreference::System);
        assert!(themes.select(&mut settings, "graphite", ThemePolarity::Dark));
        assert_eq!(settings.theme(), ThemePreference::System);
        assert_eq!(settings.theme_id(ThemePolarity::Light), BUILTIN_THEME_ID);
        assert!(themes.select(&mut settings, "graphite", ThemePolarity::Light));
        assert_eq!(settings.theme(), ThemePreference::System);
        assert_eq!(settings.theme_id(ThemePolarity::Dark), "graphite");
        let before = settings.clone();
        assert!(!themes.select(&mut settings, "missing", ThemePolarity::Dark));
        assert_eq!(settings, before);
        settings.set_theme(ThemePreference::System);
        assert_eq!(
            themes
                .effective(ThemePreference::System, false)
                .palette
                .background,
            0x181818ff
        );
        assert_eq!(
            themes
                .effective(ThemePreference::System, true)
                .palette
                .background,
            0xffffffff
        );
        settings.save(&path).unwrap();
        let (loaded, error) = AppSettings::load(&path);
        assert!(error.is_none());
        let themes = ResolvedThemes::load(&loaded, Some(&path));
        let export = temp.path().join("export.json");
        themes.export("graphite", &export).unwrap();
        assert_eq!(fs::read(&export).unwrap(), bytes);
        assert!(themes.export("graphite", &export).is_err());
        assert!(themes.remove(BUILTIN_THEME_ID).is_err());
        assert!(themes.export(BUILTIN_THEME_ID, &export).is_err());
        themes.remove("graphite").unwrap();
        assert!(source.exists());
        let themes = ResolvedThemes::load(&loaded, Some(&path));
        assert!(themes.entries().iter().all(ThemeEntry::is_bundled));
        assert!(
            themes
                .effective(ThemePreference::System, false)
                .warning
                .is_some()
        );
        assert_eq!(loaded.theme_id(ThemePolarity::Dark), "graphite");
        assert!(themes.import(&export).is_ok());
    }

    #[test]
    fn theme_catalog_rejects_invalid_imports_and_does_not_remove_changed_files() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("settings.json");
        let source = temp.path().join("download.json");
        let settings = AppSettings::default();
        let themes = ResolvedThemes::load(&settings, Some(&path));
        fs::write(&source, b"invalid").unwrap();
        assert!(themes.import(&source).is_err());
        assert!(!temp.path().join("themes").exists());
        fs::write(&source, serde_json::to_vec(&example()).unwrap()).unwrap();
        themes.import(&source).unwrap();
        let themes = ResolvedThemes::load(&settings, Some(&path));
        let installed = themes.ensure_directory().unwrap().join("graphite.json");
        fs::write(&installed, b"changed").unwrap();
        assert!(themes.remove("graphite").is_err());
        assert_eq!(fs::read(&installed).unwrap(), b"changed");
        let themes = ResolvedThemes::load(&settings, Some(&path));
        assert!(themes.entries().iter().all(ThemeEntry::is_bundled));
        assert_eq!(themes.warnings.len(), 1);
    }

    #[test]
    fn theme_builtin_slots_preserve_factory_palettes_and_system_resolution() {
        let settings = AppSettings::default();
        let themes = ResolvedThemes::load(&settings, None);
        for (mode, system, palette) in [
            (ThemePreference::Dark, true, Palette::DARK),
            (ThemePreference::Light, false, Palette::LIGHT),
            (ThemePreference::System, false, Palette::DARK),
            (ThemePreference::System, true, Palette::LIGHT),
        ] {
            let resolved = themes.effective(mode, system);
            assert_eq!(resolved.palette, palette);
            assert!(resolved.warning.is_none());
        }
        // An empty override variant must also retain the complete built-in palette.
        for base in ["dark", "light"] {
            let document = json!({"version":1,"id":"graphite","name":"Default", "variants": { (base): {"base":base} }});
            let polarity = if base == "dark" {
                ThemePolarity::Dark
            } else {
                ThemePolarity::Light
            };
            assert_eq!(
                parse(document).unwrap().palette(polarity).unwrap(),
                Palette::builtin(polarity)
            );
        }
    }

    #[test]
    fn theme_resolves_semantic_overrides_and_inherits_missing_roles() {
        let document = parse(example()).unwrap();
        let dark = document.palette(ThemePolarity::Dark).unwrap();
        assert_eq!(dark.background, 0x181818ff);
        assert_eq!(dark.foreground, 0xf0f0f0ff);
        assert_eq!(dark.primary, 0xe8e8e8ff);
        assert_eq!(dark.primary_foreground, 0x181818ff);
        assert_eq!(dark.progress, 0xe0b478ff);
        assert_eq!(dark.secondary(), 0xb0b0b0ff);
        assert_eq!(dark.popover, Palette::DARK.popover);
        assert_eq!(dark.status_positive, Palette::DARK.status_positive);
        assert_ne!(dark.primary_hover(), Palette::DARK.primary_hover());
        let light = document.palette(ThemePolarity::Light).unwrap();
        assert_eq!(light.background, 0xffffffff);
        assert_eq!(light.primary, 0x18395aff);
        // Polarity, not equality with the built-in background, controls glass.
        for opacity in [60, 80, 100] {
            let glass = light.for_window(
                test_window(opacity),
                app_core::settings::ContrastLevel::default(),
            );
            assert_eq!(glass.chrome_fill(), 0);
            assert_eq!(glass.primary, light.primary);
            assert_eq!(glass.popover, light.popover);
            assert_eq!(
                glass.workspace_background(opacity) & 255,
                (u32::from(opacity) * 255 + 50) / 100
            );
            assert_eq!(glass.control_hover() & 255, glass.control & 255);
        }
        assert_eq!(
            dark.for_window(
                test_window(60),
                app_core::settings::ContrastLevel::default()
            )
            .chrome_fill(),
            dark.background
        );
    }

    fn test_window(opacity: u8) -> app_core::settings::WindowBackground {
        use app_core::settings::{BackgroundMode, WindowBackground};
        WindowBackground {
            opacity,
            mode: if opacity == 100 {
                BackgroundMode::Opaque
            } else {
                BackgroundMode::Blurred
            },
        }
    }

    #[test]
    fn custom_palette_contrast_preserves_opaque_surfaces() {
        use app_core::settings::ContrastLevel;
        let mut custom = example();
        let colors = &mut custom["variants"]["dark"]["colors"];
        colors["control_surface"] = json!("#282828");
        colors["secondary_foreground"] = json!("#ABABAB");
        let document = parse(custom).unwrap();
        for polarity in [ThemePolarity::Dark, ThemePolarity::Light] {
            let base = document.palette(polarity).unwrap();
            for opacity in [60, 85, 95, 100] {
                let mut previous = [0.; 10];
                let mut previous_alpha = 0;
                for level in [0, 50, 100] {
                    let palette = base.for_window(test_window(opacity), ContrastLevel::new(level));
                    let ratios = [
                        palette.foreground,
                        palette.secondary(),
                        palette.faint(),
                        palette.disabled(),
                        palette.border(),
                        palette.separator(),
                        palette.track(),
                        palette.status_positive,
                        palette.status_negative,
                        palette.status_pending,
                    ]
                    .map(|ink| contrast(ink, palette.background));
                    for (role, (ratio, prior)) in ratios.into_iter().zip(previous).enumerate() {
                        assert!(
                            ratio >= prior,
                            "{polarity:?} at {opacity}% opacity {level}% contrast, role {role}: {ratio} < {prior}"
                        );
                    }
                    previous = ratios;
                    let alpha = palette.control & 255;
                    assert!(
                        alpha >= previous_alpha,
                        "{polarity:?} at {opacity}% opacity {level}% contrast: {alpha} < {previous_alpha}"
                    );
                    previous_alpha = alpha;
                    assert_eq!(palette.primary, base.primary);
                    assert_eq!(palette.popover, base.popover);
                    assert_eq!(
                        palette.workspace_background(opacity),
                        base.workspace_background(opacity)
                    );
                    assert_eq!(palette.control & 0xffffff00, base.control & 0xffffff00);
                    assert_ne!(palette.control_hover(), palette.control_pressed());
                }
            }
        }
    }

    #[test]
    fn theme_schema_rejects_unsupported_and_unreadable_definitions() {
        for (key, invalid) in [
            ("version", json!(2)),
            ("id", json!("../graphite")),
            ("id", json!("apollo")),
            ("id", json!("another")),
            ("name", json!(" ")),
            ("variants", json!({})),
            ("variants", json!({"dark": {"base":"light"}})),
        ] {
            let mut doc = example();
            doc[key] = invalid;
            assert!(parse(doc).is_err(), "accepted {key}");
        }
        for (key, invalid) in [
            ("unknown_role", json!("#FFFFFF")),
            ("background", json!("#12345678")),
            ("foreground", json!("not-a-color")),
            ("foreground", json!("#181818")),
            ("accent_foreground", json!("#E8E8E8")),
            ("progress", json!("#181818")),
        ] {
            let mut doc = example();
            doc["variants"]["dark"]["colors"][key] = invalid;
            assert!(parse(doc).is_err(), "accepted {key}");
        }
        assert!(ThemeDocument::parse(&vec![b' '; MAX_THEME_BYTES + 1], "graphite").is_err());
    }

    #[test]
    fn theme_requested_slots_survive_migration_restart_fallback_and_reset() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("settings.json");
        fs::write(&path, r#"{"theme":"system","corner_radius":7}"#).unwrap();
        let (legacy, error) = AppSettings::load(&path);
        assert!(error.is_none());
        assert_eq!(legacy.theme_id(ThemePolarity::Dark), BUILTIN_THEME_ID);
        assert_eq!(legacy.theme_id(ThemePolarity::Light), BUILTIN_THEME_ID);
        assert_eq!(legacy.corner_radius(), 7);
        fs::write(&path, r#"{"theme":"system","dark_theme":"graphite","light_theme":"missing","corner_radius":7}"#).unwrap();
        let folder = temp.path().join("themes");
        fs::create_dir(&folder).unwrap();
        let file = folder.join("graphite.json");
        fs::write(&file, serde_json::to_vec(&example()).unwrap()).unwrap();
        let (mut settings, error) = AppSettings::load(&path);
        assert!(error.is_none());
        let resolved = ResolvedThemes::load(&settings, Some(&path));
        assert_eq!(
            resolved
                .effective(ThemePreference::System, false)
                .palette
                .background,
            0x181818ff
        );
        let light = resolved.effective(ThemePreference::System, true);
        assert_eq!(light.palette, Palette::LIGHT);
        assert!(light.warning.is_some());
        settings.save(&path).unwrap();
        assert_eq!(AppSettings::load(&path), (settings.clone(), None));
        fs::remove_file(&file).unwrap();
        // A repaint/system change consumes the retained palette, not disk contents.
        assert_eq!(
            resolved
                .effective(ThemePreference::Dark, false)
                .palette
                .background,
            0x181818ff
        );
        let restarted = ResolvedThemes::load(&settings, Some(&path));
        assert_eq!(
            restarted.effective(ThemePreference::Dark, true).palette,
            Palette::DARK
        );
        assert!(
            restarted
                .effective(ThemePreference::Dark, true)
                .warning
                .is_some()
        );
        assert_eq!(settings.theme_id(ThemePolarity::Dark), "graphite");
        assert!(!settings.appearance_is_default());
        settings.reset_appearance();
        assert!(settings.appearance_is_default());
        assert_eq!(settings.theme_id(ThemePolarity::Light), BUILTIN_THEME_ID);
    }

    #[test]
    fn theme_missing_variant_invalid_file_and_unsafe_ids_fall_back() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("themes");
        fs::create_dir(&folder).unwrap();
        let path = temp.path().join("settings.json");
        let mut doc = example();
        doc["variants"].as_object_mut().unwrap().remove("light");
        fs::write(
            folder.join("graphite.json"),
            serde_json::to_vec(&doc).unwrap(),
        )
        .unwrap();
        let settings: AppSettings =
            serde_json::from_value(json!({"dark_theme":"graphite","light_theme":"graphite"}))
                .unwrap();
        let resolved = ResolvedThemes::load(&settings, Some(&path));
        assert_eq!(
            resolved.effective(ThemePreference::Light, false).palette,
            Palette::LIGHT
        );
        assert!(
            resolved
                .effective(ThemePreference::Light, false)
                .warning
                .is_some()
        );
        fs::write(folder.join("graphite.json"), b"broken").unwrap();
        assert!(
            ResolvedThemes::load(&settings, Some(&path))
                .effective(ThemePreference::Dark, false)
                .warning
                .is_some()
        );
        for invalid in ["../escape", "C:\\theme", "CON", "con", "com1", "", "a/b"] {
            let settings: AppSettings =
                serde_json::from_value(json!({"dark_theme":invalid,"light_theme":"graphite"}))
                    .unwrap();
            assert_eq!(settings.theme_id(ThemePolarity::Dark), BUILTIN_THEME_ID);
            assert_eq!(settings.theme_id(ThemePolarity::Light), "graphite");
        }
    }
}

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub(crate) mod operations;
pub(crate) mod shortcuts;
pub(crate) mod window;
use window::{RememberedWindow, WindowPreferences};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ThemePreference {
    #[default]
    Dark,
    Light,
    System,
}

impl ThemePreference {
    fn parse(value: &str) -> Self {
        match value {
            "light" => Self::Light,
            "system" => Self::System,
            _ => Self::Dark,
        }
    }
}

fn deserialize_theme_preference<'de, D>(deserializer: D) -> Result<ThemePreference, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(value
        .as_str()
        .map(ThemePreference::parse)
        .unwrap_or_default())
}

/// A family ID identifies an installed theme, independent of its display name.
/// The reserved `apollo` family supplies the two built-in variants.
pub(crate) const BUILTIN_THEME_ID: &str = "apollo";

pub(crate) fn valid_theme_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 64
        && bytes[0].is_ascii_lowercase()
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
        && !matches!(id, "con" | "prn" | "aux" | "nul")
        && !(id.len() == 4
            && (id.starts_with("com") || id.starts_with("lpt"))
            && bytes[3].is_ascii_digit())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
struct ThemeId(String);

impl Default for ThemeId {
    fn default() -> Self {
        Self(BUILTIN_THEME_ID.to_owned())
    }
}

fn deserialize_theme_id<'de, D>(deserializer: D) -> Result<ThemeId, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(value
        .as_str()
        .filter(|id| valid_theme_id(id))
        .map(|id| ThemeId(id.to_owned()))
        .unwrap_or_default())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ThemePolarity {
    Dark,
    Light,
}

impl ThemePreference {
    #[cfg(any(windows, test))]
    pub(crate) const fn polarity(self, system_is_light: bool) -> ThemePolarity {
        match self {
            Self::Light => ThemePolarity::Light,
            Self::System if system_is_light => ThemePolarity::Light,
            Self::Dark | Self::System => ThemePolarity::Dark,
        }
    }
}

pub(crate) const DEFAULT_TYPEFACE: &str = "Geist";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
struct TypefacePreference(String);

impl Default for TypefacePreference {
    fn default() -> Self {
        Self(DEFAULT_TYPEFACE.to_owned())
    }
}

impl TypefacePreference {
    fn parse(value: &str) -> Option<Self> {
        let value = value.trim();
        (!value.is_empty() && !value.chars().any(char::is_control)).then(|| Self(value.to_owned()))
    }
}

fn deserialize_typeface<'de, D>(deserializer: D) -> Result<TypefacePreference, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(value
        .as_str()
        .and_then(TypefacePreference::parse)
        .unwrap_or_default())
}

pub(crate) const MIN_FONT_SIZE: u8 = 6;
pub(crate) const MAX_FONT_SIZE: u8 = 72;
pub(crate) const DEFAULT_FONT_SIZE: u8 = 14;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(transparent)]
struct FontSize(u8);

impl Default for FontSize {
    fn default() -> Self {
        Self(DEFAULT_FONT_SIZE)
    }
}

impl FontSize {
    fn parse(value: u8) -> Option<Self> {
        (MIN_FONT_SIZE..=MAX_FONT_SIZE)
            .contains(&value)
            .then_some(Self(value))
    }
}

fn deserialize_font_size<'de, D>(deserializer: D) -> Result<FontSize, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(value
        .as_u64()
        .and_then(|value| u8::try_from(value).ok())
        .and_then(FontSize::parse)
        .unwrap_or_default())
}

pub(crate) const MIN_UI_ZOOM: u8 = 80;
pub(crate) const MAX_UI_ZOOM: u8 = 150;
pub(crate) const DEFAULT_UI_ZOOM: u8 = 100;
pub(crate) const UI_ZOOM_STEP: u8 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(transparent)]
struct UiZoom(u8);

impl Default for UiZoom {
    fn default() -> Self {
        Self(DEFAULT_UI_ZOOM)
    }
}

impl UiZoom {
    fn parse(value: u8) -> Option<Self> {
        ((MIN_UI_ZOOM..=MAX_UI_ZOOM).contains(&value) && value.is_multiple_of(UI_ZOOM_STEP))
            .then_some(Self(value))
    }
}

fn deserialize_ui_zoom<'de, D>(deserializer: D) -> Result<UiZoom, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(value
        .as_u64()
        .and_then(|value| u8::try_from(value).ok())
        .and_then(UiZoom::parse)
        .unwrap_or_default())
}

pub(crate) const MIN_CORNER_RADIUS: u8 = 0;
pub(crate) const MAX_CORNER_RADIUS: u8 = 24;
#[cfg(any(windows, test))]
pub(crate) const ROUNDED_CORNER_RADIUS: u8 = 12;
pub(crate) const DEFAULT_CORNER_RADIUS: u8 = 4;

/// Selection intent is independent of the numeric radius.
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RadiusChoice {
    Square,
    Soft,
    Rounded,
    Custom,
}

#[cfg(any(windows, test))]
impl RadiusChoice {
    pub(crate) const fn preset(self) -> Option<u8> {
        match self {
            Self::Square => Some(MIN_CORNER_RADIUS),
            Self::Soft => Some(DEFAULT_CORNER_RADIUS),
            Self::Rounded => Some(ROUNDED_CORNER_RADIUS),
            Self::Custom => None,
        }
    }

    const fn for_radius(radius: u8) -> Self {
        match radius {
            MIN_CORNER_RADIUS => Self::Square,
            DEFAULT_CORNER_RADIUS => Self::Soft,
            ROUNDED_CORNER_RADIUS => Self::Rounded,
            _ => Self::Custom,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(transparent)]
struct CornerRadius(u8);

impl Default for CornerRadius {
    fn default() -> Self {
        Self(DEFAULT_CORNER_RADIUS)
    }
}

impl CornerRadius {
    fn parse(value: u8) -> Option<Self> {
        (MIN_CORNER_RADIUS..=MAX_CORNER_RADIUS)
            .contains(&value)
            .then_some(Self(value))
    }
}

fn deserialize_corner_radius<'de, D>(deserializer: D) -> Result<CornerRadius, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(value
        .as_u64()
        .and_then(|value| u8::try_from(value).ok())
        .and_then(CornerRadius::parse)
        .unwrap_or_default())
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum InterfaceDensity {
    Compact,
    #[default]
    Standard,
    Comfortable,
}

fn deserialize_interface_density<'de, D>(deserializer: D) -> Result<InterfaceDensity, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(match value.as_str() {
        Some("compact") => InterfaceDensity::Compact,
        Some("comfortable") => InterfaceDensity::Comfortable,
        _ => InterfaceDensity::Standard,
    })
}

pub(crate) const MIN_WINDOW_OPACITY: u8 = 60;
pub(crate) const MAX_WINDOW_OPACITY: u8 = 95;
pub(crate) const DEFAULT_WINDOW_OPACITY: u8 = 85;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
struct WindowPreference {
    window_translucent: bool,
    window_opacity: u8,
}
impl Default for WindowPreference {
    fn default() -> Self {
        Self {
            window_translucent: false,
            window_opacity: DEFAULT_WINDOW_OPACITY,
        }
    }
}
impl<'de> Deserialize<'de> for WindowPreference {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Saved {
            #[serde(default)]
            window_translucent: serde_json::Value,
            #[serde(default)]
            window_opacity: serde_json::Value,
        }
        let saved = Saved::deserialize(deserializer)?;
        let opacity = saved
            .window_opacity
            .as_u64()
            .filter(|v| (u64::from(MIN_WINDOW_OPACITY)..=100).contains(v));
        let explicit = saved.window_translucent.as_bool();
        Ok(Self {
            window_translucent: explicit.unwrap_or_else(|| opacity.is_some_and(|v| v < 100)),
            window_opacity: match (explicit, opacity) {
                (None, Some(100)) | (_, None) => DEFAULT_WINDOW_OPACITY,
                (_, Some(v)) => v.min(u64::from(MAX_WINDOW_OPACITY)) as u8,
            },
        })
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum WindowBackdrop {
    #[default]
    Blur,
    Mica,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub(crate) struct ContrastLevel(u8);
impl<'de> Deserialize<'de> for ContrastLevel {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        Ok(Self(value.as_u64().filter(|v| *v <= 100).unwrap_or(0) as u8))
    }
}
#[cfg(any(windows, test))]
impl ContrastLevel {
    pub(crate) fn new(value: u8) -> Self {
        Self(value.min(100))
    }
    pub(crate) fn value(self) -> u8 {
        self.0
    }
    pub(crate) fn target(self) -> f64 {
        4.5 + 2.5 * f64::from(self.0) / 100.
    }
}
#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WindowCapabilities {
    pub(crate) composition: bool,
    pub(crate) mica: bool,
    pub(crate) high_contrast: bool,
}
#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BackgroundMode {
    Opaque,
    Blurred,
    Mica,
}
#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WindowBackground {
    pub(crate) opacity: u8,
    pub(crate) mode: BackgroundMode,
}

pub(crate) const ANIMATION_SPEEDS: [u8; 4] = [50, 100, 150, 200];
pub(crate) const DEFAULT_ANIMATION_SPEED: u8 = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(transparent)]
struct AnimationSpeed(u8);

impl Default for AnimationSpeed {
    fn default() -> Self {
        Self(DEFAULT_ANIMATION_SPEED)
    }
}

impl AnimationSpeed {
    fn parse(value: u8) -> Option<Self> {
        ANIMATION_SPEEDS.contains(&value).then_some(Self(value))
    }
}

fn deserialize_animation_speed<'de, D>(deserializer: D) -> Result<AnimationSpeed, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(value
        .as_u64()
        .and_then(|value| u8::try_from(value).ok())
        .filter(|value| (1..=200).contains(value))
        .and_then(|value| {
            ANIMATION_SPEEDS.into_iter().min_by_key(|speed| {
                // Preserve old custom speeds by snapping to the closest preset; ties prefer faster.
                (speed.abs_diff(value), std::cmp::Reverse(*speed))
            })
        })
        .and_then(AnimationSpeed::parse)
        .unwrap_or_default())
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ReduceMotion {
    #[default]
    System,
    Always,
    Never,
}

impl ReduceMotion {
    #[cfg(any(windows, test))]
    pub(crate) const fn resolve(self, system: bool) -> bool {
        match self {
            Self::System => system,
            Self::Always => true,
            Self::Never => false,
        }
    }
}

fn deserialize_reduce_motion<'de, D>(deserializer: D) -> Result<ReduceMotion, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(match value.as_str() {
        Some("always") => ReduceMotion::Always,
        Some("never") => ReduceMotion::Never,
        _ => ReduceMotion::System,
    })
}

/// Stable preference IDs are independent of which packs are currently shipped.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum IconPackPreference {
    #[default]
    Lucide,
    Tabler,
    Phosphor,
    Iconoir,
    Reicon,
}

fn deserialize_icon_pack<'de, D>(deserializer: D) -> Result<IconPackPreference, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(match value.as_str() {
        Some("tabler") => IconPackPreference::Tabler,
        Some("phosphor") => IconPackPreference::Phosphor,
        Some("iconoir") => IconPackPreference::Iconoir,
        Some("reicon") => IconPackPreference::Reicon,
        _ => IconPackPreference::Lucide,
    })
}

// Treat malformed individual preferences as defaults without losing other settings.
fn deserialize_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned + Default,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum StartupView {
    #[default]
    Home,
    Queue,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DefaultOperation {
    #[default]
    AudioMix,
    VideoUpscale,
    Remux,
    AudioExtract,
    FrameCapture,
    LastUsed,
}

impl DefaultOperation {
    pub(crate) fn resolve(self, last: crate::app::Operation) -> crate::app::Operation {
        use crate::app::Operation;
        match self {
            Self::AudioMix => Operation::AudioMix,
            Self::VideoUpscale => Operation::VideoUpscale,
            Self::Remux => Operation::Remux,
            Self::AudioExtract => Operation::AudioExtract,
            Self::FrameCapture => Operation::FrameCapture,
            Self::LastUsed => last,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum HelpTooltips {
    #[default]
    Default,
    Reduced,
    Off,
}

impl HelpTooltips {
    #[cfg(any(windows, test))]
    pub(crate) fn show(self, redundant: bool) -> bool {
        match self {
            Self::Default => true,
            Self::Reduced => !redundant,
            Self::Off => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct InterfaceSettings {
    #[serde(deserialize_with = "deserialize_default")]
    pub(crate) startup_view: StartupView,
    #[serde(deserialize_with = "deserialize_default")]
    pub(crate) default_operation: DefaultOperation,
    #[serde(deserialize_with = "deserialize_default")]
    pub(crate) show_operation_icons: bool,
    #[serde(deserialize_with = "deserialize_default")]
    pub(crate) help_tooltips: HelpTooltips,
    #[serde(deserialize_with = "deserialize_source_metadata")]
    pub(crate) show_source_metadata: bool,
    #[serde(deserialize_with = "deserialize_default")]
    pub(crate) window: WindowPreferences,
}

fn deserialize_source_metadata<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(value.as_bool().unwrap_or(true))
}

impl Default for InterfaceSettings {
    fn default() -> Self {
        Self {
            startup_view: StartupView::Home,
            default_operation: DefaultOperation::AudioMix,
            show_operation_icons: false,
            help_tooltips: HelpTooltips::Default,
            show_source_metadata: true,
            window: WindowPreferences::default(),
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct AppSettings {
    #[serde(default, deserialize_with = "deserialize_theme_preference")]
    theme: ThemePreference,
    #[serde(default, deserialize_with = "deserialize_theme_id")]
    dark_theme: ThemeId,
    #[serde(default, deserialize_with = "deserialize_theme_id")]
    light_theme: ThemeId,
    #[serde(default, deserialize_with = "deserialize_typeface")]
    typeface: TypefacePreference,
    #[serde(default, deserialize_with = "deserialize_font_size")]
    font_size: FontSize,
    #[serde(default, deserialize_with = "deserialize_ui_zoom")]
    ui_zoom: UiZoom,
    #[serde(
        default,
        deserialize_with = "deserialize_default",
        skip_serializing_if = "std::ops::Not::not"
    )]
    constrain_content_width: bool,
    #[serde(default, deserialize_with = "deserialize_corner_radius")]
    corner_radius: CornerRadius,
    // Disambiguates explicit Custom from a matching preset; older settings
    // without this flag retain their inferred selection.
    #[serde(
        default,
        deserialize_with = "deserialize_default",
        skip_serializing_if = "std::ops::Not::not"
    )]
    corner_radius_custom: bool,
    #[serde(default, deserialize_with = "deserialize_interface_density")]
    interface_density: InterfaceDensity,
    #[serde(default, deserialize_with = "deserialize_icon_pack")]
    icon_pack: IconPackPreference,
    #[serde(default, deserialize_with = "deserialize_animation_speed")]
    animation_speed: AnimationSpeed,
    #[serde(default, deserialize_with = "deserialize_reduce_motion")]
    reduce_motion: ReduceMotion,
    #[serde(flatten)]
    window: WindowPreference,
    #[serde(default, deserialize_with = "deserialize_default")]
    window_backdrop: WindowBackdrop,
    #[serde(default)]
    contrast: ContrastLevel,
    #[serde(default, deserialize_with = "deserialize_default")]
    pub(crate) interface: InterfaceSettings,
    #[serde(
        default,
        deserialize_with = "deserialize_default",
        skip_serializing_if = "Option::is_none"
    )]
    remembered_window: Option<RememberedWindow>,
    #[serde(default, deserialize_with = "deserialize_default")]
    last_operation: crate::app::Operation,
    #[serde(
        default,
        skip_serializing_if = "shortcuts::ShortcutPreferences::is_default"
    )]
    pub(crate) shortcuts: shortcuts::ShortcutPreferences,
    #[serde(
        default,
        deserialize_with = "deserialize_default",
        skip_serializing_if = "operations::OperationDefaults::is_default"
    )]
    pub(crate) operations: operations::OperationDefaults,
    #[serde(
        default,
        deserialize_with = "deserialize_default",
        skip_serializing_if = "operations::OutputDefaults::is_default"
    )]
    pub(crate) output_defaults: operations::OutputDefaults,
    last_source_directory: Option<PathBuf>,
    last_output_directory: Option<PathBuf>,
}

impl AppSettings {
    #[cfg(any(windows, test))]
    pub(crate) fn remembered_window(&self) -> Option<&RememberedWindow> {
        self.remembered_window
            .as_ref()
            .filter(|g| self.interface.window.remember_geometry && g.valid())
    }

    #[cfg(any(windows, test))]
    pub(crate) fn remember_window(&mut self, geometry: RememberedWindow) {
        if self.interface.window.remember_geometry && geometry.valid() {
            self.remembered_window = Some(geometry);
        }
    }

    #[cfg(any(windows, test))]
    pub(crate) fn update_interface(&mut self, change: impl FnOnce(&mut InterfaceSettings)) {
        let remembered = self.interface.window.remember_geometry;
        change(&mut self.interface);
        if remembered != self.interface.window.remember_geometry
            || !self.interface.window.remember_geometry
        {
            self.remembered_window = None;
        }
    }

    pub(crate) fn initial_operation(&self) -> crate::app::Operation {
        self.interface
            .default_operation
            .resolve(self.last_operation)
    }

    #[cfg(any(windows, test))]
    pub(crate) fn last_operation(&self) -> crate::app::Operation {
        self.last_operation
    }

    pub(crate) fn remember_operation(&mut self, operation: crate::app::Operation) {
        self.last_operation = operation;
    }

    #[cfg(any(windows, test))]
    pub(crate) fn theme(&self) -> ThemePreference {
        self.theme
    }

    #[cfg(any(windows, test))]
    pub(crate) fn set_theme(&mut self, theme: ThemePreference) {
        self.theme = theme;
    }

    #[cfg(any(windows, test))]
    pub(crate) fn theme_id(&self, polarity: ThemePolarity) -> &str {
        match polarity {
            ThemePolarity::Dark => &self.dark_theme.0,
            ThemePolarity::Light => &self.light_theme.0,
        }
    }

    #[cfg(any(windows, test))]
    pub(crate) fn set_theme_id(&mut self, polarity: ThemePolarity, id: &str) {
        if !valid_theme_id(id) {
            return;
        }
        let slot = match polarity {
            ThemePolarity::Dark => &mut self.dark_theme,
            ThemePolarity::Light => &mut self.light_theme,
        };
        *slot = ThemeId(id.to_owned());
    }

    #[cfg(any(windows, test))]
    pub(crate) fn typeface(&self) -> &str {
        &self.typeface.0
    }

    #[cfg(any(windows, test))]
    pub(crate) fn set_typeface(&mut self, family: &str) {
        if let Some(preference) = TypefacePreference::parse(family) {
            self.typeface = preference;
        }
    }

    #[cfg(any(windows, test))]
    pub(crate) fn font_size(&self) -> u8 {
        self.font_size.0
    }

    #[cfg(any(windows, test))]
    pub(crate) fn set_font_size(&mut self, size: u8) {
        if let Some(size) = FontSize::parse(size) {
            self.font_size = size;
        }
    }

    #[cfg(any(windows, test))]
    pub(crate) fn ui_zoom(&self) -> u8 {
        self.ui_zoom.0
    }

    #[cfg(any(windows, test))]
    pub(crate) fn set_ui_zoom(&mut self, zoom: u8) {
        if let Some(zoom) = UiZoom::parse(zoom) {
            self.ui_zoom = zoom;
        }
    }

    #[cfg(any(windows, test))]
    pub(crate) fn constrain_content_width(&self) -> bool {
        self.constrain_content_width
    }

    #[cfg(any(windows, test))]
    pub(crate) fn set_constrain_content_width(&mut self, enabled: bool) {
        self.constrain_content_width = enabled;
    }

    #[cfg(any(windows, test))]
    pub(crate) fn corner_radius(&self) -> u8 {
        self.corner_radius.0
    }

    #[cfg(any(windows, test))]
    pub(crate) fn set_corner_radius(&mut self, radius: u8) {
        if let Some(radius) = CornerRadius::parse(radius) {
            self.corner_radius = radius;
            self.corner_radius_custom = RadiusChoice::for_radius(radius.0) != RadiusChoice::Custom;
        }
    }

    #[cfg(any(windows, test))]
    pub(crate) fn corner_radius_choice(&self) -> RadiusChoice {
        if self.corner_radius_custom {
            RadiusChoice::Custom
        } else {
            RadiusChoice::for_radius(self.corner_radius())
        }
    }

    #[cfg(any(windows, test))]
    pub(crate) fn select_corner_radius(&mut self, choice: RadiusChoice) {
        if let Some(radius) = choice.preset() {
            self.corner_radius = CornerRadius(radius);
            self.corner_radius_custom = false;
        } else {
            self.set_corner_radius(self.corner_radius());
        }
    }

    #[cfg(any(windows, test))]
    pub(crate) fn interface_density(&self) -> InterfaceDensity {
        self.interface_density
    }

    #[cfg(any(windows, test))]
    pub(crate) fn set_interface_density(&mut self, density: InterfaceDensity) {
        self.interface_density = density;
    }

    #[cfg(any(windows, test))]
    pub(crate) fn icon_pack(&self) -> IconPackPreference {
        self.icon_pack
    }

    #[cfg(any(windows, test))]
    pub(crate) fn set_icon_pack(&mut self, preference: IconPackPreference) {
        self.icon_pack = preference;
    }

    #[cfg(any(windows, test))]
    pub(crate) fn animation_speed(&self) -> u8 {
        self.animation_speed.0
    }

    #[cfg(any(windows, test))]
    pub(crate) fn set_animation_speed(&mut self, speed: u8) {
        if let Some(speed) = AnimationSpeed::parse(speed) {
            self.animation_speed = speed;
        }
    }

    #[cfg(any(windows, test))]
    pub(crate) fn reduce_motion(&self) -> ReduceMotion {
        self.reduce_motion
    }

    #[cfg(any(windows, test))]
    pub(crate) fn set_reduce_motion(&mut self, preference: ReduceMotion) {
        self.reduce_motion = preference;
    }

    #[cfg(any(windows, test))]
    pub(crate) fn window_opacity(&self) -> u8 {
        self.window.window_opacity
    }
    #[cfg(any(windows, test))]
    pub(crate) fn set_window_opacity(&mut self, opacity: u8) {
        if (MIN_WINDOW_OPACITY..=MAX_WINDOW_OPACITY).contains(&opacity) {
            self.window.window_opacity = opacity;
        }
    }
    #[cfg(any(windows, test))]
    pub(crate) fn set_window_translucent(&mut self, enabled: bool) {
        self.window.window_translucent = enabled;
    }
    #[cfg(any(windows, test))]
    pub(crate) fn window_backdrop(&self) -> WindowBackdrop {
        self.window_backdrop
    }
    #[cfg(any(windows, test))]
    pub(crate) fn set_window_backdrop(&mut self, backdrop: WindowBackdrop) {
        self.window_backdrop = backdrop;
    }
    #[cfg(any(windows, test))]
    pub(crate) fn set_contrast(&mut self, value: u8) {
        if value <= 100 {
            self.contrast = ContrastLevel::new(value);
        }
    }
    #[cfg(any(windows, test))]
    pub(crate) fn effective_contrast(&self, caps: WindowCapabilities) -> ContrastLevel {
        if caps.high_contrast {
            ContrastLevel(100)
        } else {
            self.contrast
        }
    }
    #[cfg(any(windows, test))]
    pub(crate) fn window_background(&self, caps: WindowCapabilities) -> WindowBackground {
        if !caps.composition || caps.high_contrast || !self.window.window_translucent {
            return WindowBackground {
                opacity: 100,
                mode: BackgroundMode::Opaque,
            };
        }
        let mode = if self.window_backdrop() == WindowBackdrop::Mica && caps.mica {
            BackgroundMode::Mica
        } else {
            BackgroundMode::Blurred
        };
        WindowBackground {
            opacity: self.window_opacity(),
            mode,
        }
    }

    #[cfg(test)]
    pub(crate) fn appearance_is_default(&self) -> bool {
        self.theme == ThemePreference::default()
            && self.dark_theme == ThemeId::default()
            && self.light_theme == ThemeId::default()
            && self.typeface == TypefacePreference::default()
            && self.font_size == FontSize::default()
            && self.ui_zoom == UiZoom::default()
            && !self.constrain_content_width
            && self.corner_radius == CornerRadius::default()
            && !self.corner_radius_custom
            && self.interface_density == InterfaceDensity::default()
            && self.icon_pack == IconPackPreference::default()
            && self.animation_speed == AnimationSpeed::default()
            && self.reduce_motion == ReduceMotion::default()
            && self.window == WindowPreference::default()
            && self.window_backdrop == WindowBackdrop::default()
            && self.contrast == ContrastLevel::default()
    }

    #[cfg(test)]
    pub(crate) fn reset_appearance(&mut self) {
        self.theme = ThemePreference::default();
        self.dark_theme = ThemeId::default();
        self.light_theme = ThemeId::default();
        self.typeface = TypefacePreference::default();
        self.font_size = FontSize::default();
        self.ui_zoom = UiZoom::default();
        self.constrain_content_width = false;
        self.corner_radius = CornerRadius::default();
        self.corner_radius_custom = false;
        self.interface_density = InterfaceDensity::default();
        self.icon_pack = IconPackPreference::default();
        self.animation_speed = AnimationSpeed::default();
        self.reduce_motion = ReduceMotion::default();
        self.window = WindowPreference::default();
        self.window_backdrop = WindowBackdrop::default();
        self.contrast = ContrastLevel::default();
    }

    pub(crate) fn source_directory(&self) -> Option<PathBuf> {
        existing_directory(self.last_source_directory.as_deref())
    }

    pub(crate) fn output_directory(&self, source_fallback: &Path) -> Option<PathBuf> {
        existing_directory(self.last_output_directory.as_deref())
            .or_else(|| existing_directory(Some(source_fallback)))
    }

    /// Capture the selected existing directory, or fall back to each source folder.
    pub(crate) fn output_seed(&self) -> Option<PathBuf> {
        use operations::OutputDestination;
        let selected = match self.output_defaults.destination {
            OutputDestination::Source => None,
            OutputDestination::LastOutput => self.last_output_directory.as_deref(),
            OutputDestination::Custom => self.output_defaults.custom_directory.as_deref(),
        };
        existing_directory(selected.filter(|path| path.is_absolute()))
    }

    #[cfg(any(windows, test))]
    pub(crate) fn choose_output_directory(&mut self, path: PathBuf) -> bool {
        if !path.is_absolute() || !path.is_dir() {
            return false;
        }
        self.output_defaults.custom_directory = Some(path);
        self.output_defaults.destination = operations::OutputDestination::Custom;
        true
    }

    #[cfg(test)]
    pub(crate) fn reset_operation_defaults(&mut self) {
        self.operations = Default::default();
        self.output_defaults = Default::default();
    }

    pub(crate) fn remember_source(&mut self, selected_path: &Path) {
        self.last_source_directory = selected_path.parent().map(Path::to_path_buf);
    }

    pub(crate) fn remember_output(&mut self, selected_path: &Path) {
        self.last_output_directory = selected_path.parent().map(Path::to_path_buf);
    }
}

/// Windows preferences live beside (but never overwrite) the retired eframe data.
#[cfg(windows)]
pub(crate) fn settings_path() -> Result<PathBuf, String> {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .map(|path| path.join("Apollo").join("data").join("settings.json"))
        .ok_or_else(|| "Could not locate AppData. Restore the APPDATA environment variable to save preferences.".into())
}

#[cfg(any(windows, test))]
impl AppSettings {
    pub(crate) fn load(path: &Path) -> (Self, Option<String>) {
        use std::{fs, io::ErrorKind};
        let result = match fs::read(path) {
            Ok(bytes) => serde_json::from_slice::<serde_json::Value>(&bytes)
                .and_then(|mut value| {
                    // The old zero-speed setting meant no motion. Preserve that intent.
                    if let Some(object) = value.as_object_mut()
                        && !object.contains_key("reduce_motion")
                        && object
                            .get("animation_speed")
                            .and_then(serde_json::Value::as_u64)
                            == Some(0)
                    {
                        object.insert("reduce_motion".into(), serde_json::json!("always"));
                    }
                    serde_json::from_value(value)
                })
                .map_err(|error| error.to_string()),
            Err(error) if error.kind() == ErrorKind::NotFound => return (Self::default(), None),
            Err(error) => Err(error.to_string()),
        };
        match result {
            Ok(settings) => (settings, None),
            Err(error) => (
                Self::default(),
                Some(format!(
                    "Could not read preferences at {}: {error}. Defaults are in use; check the file and its permissions.",
                    path.display()
                )),
            ),
        }
    }

    /// Publish only complete JSON. A failed write leaves the existing file intact.
    pub(crate) fn save(&self, path: &Path) -> Result<(), String> {
        use std::{fs, io::Write};
        let write = || -> Result<(), Box<dyn std::error::Error>> {
            let directory = path
                .parent()
                .ok_or("Settings path has no parent directory")?;
            fs::create_dir_all(directory)?;
            let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
            serde_json::to_writer(&mut temporary, self)?;
            temporary.write_all(b"\n")?;
            temporary.as_file().sync_all()?;
            temporary.persist(path)?;
            Ok(())
        };
        write().map_err(|error| format!("Could not save preferences at {}: {error}. Check the directory and permissions, then retry.", path.display()))
    }
}

fn existing_directory(path: Option<&Path>) -> Option<PathBuf> {
    path.filter(|path| path.is_dir()).map(Path::to_path_buf)
}

#[cfg(test)]
mod tests {
    use super::{
        AppSettings, BackgroundMode, IconPackPreference, MAX_CORNER_RADIUS, MIN_CORNER_RADIUS,
        ReduceMotion, ThemePreference, WindowBackground,
    };
    use std::{fs, path::Path};

    #[test]
    fn interface_preferences_round_trip_without_resetting_other_categories() {
        use super::{DefaultOperation, HelpTooltips, InterfaceSettings, StartupView};
        use crate::app::Operation;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let mut settings = AppSettings::default();
        settings.set_theme(ThemePreference::Light);
        settings.remember_source(&dir.path().join("clip.mp4"));
        settings.interface = InterfaceSettings {
            startup_view: StartupView::Queue,
            default_operation: DefaultOperation::LastUsed,
            show_operation_icons: true,
            help_tooltips: HelpTooltips::Off,
            show_source_metadata: false,
            ..InterfaceSettings::default()
        };
        settings.remember_operation(Operation::FrameCapture);
        settings.save(&path).unwrap();
        let (mut restored, error) = AppSettings::load(&path);
        assert_eq!(error, None);
        assert_eq!(restored, settings);
        assert_eq!(restored.initial_operation(), Operation::FrameCapture);
        restored.reset_appearance();
        assert_eq!(restored.interface, settings.interface);
        restored.set_theme(ThemePreference::Light);
        restored.interface = InterfaceSettings::default();
        assert_eq!(restored.theme(), ThemePreference::Light);
        assert_eq!(restored.source_directory().as_deref(), Some(dir.path()));
        assert_eq!(restored.last_operation(), Operation::FrameCapture);
        assert_eq!(restored.initial_operation(), Operation::AudioMix);
    }

    #[test]
    fn interface_preferences_migrate_and_recover_individually() {
        use super::{DefaultOperation, HelpTooltips, InterfaceSettings, StartupView};
        use crate::app::Operation;
        let old: AppSettings = serde_json::from_str(r#"{"theme":"light"}"#).unwrap();
        assert_eq!(old.interface, InterfaceSettings::default());
        assert_eq!(old.initial_operation(), Operation::AudioMix);
        let invalid: AppSettings = serde_json::from_str(
            r#"{
            "theme":"light", "last_operation":"unknown", "interface":{
                "startup_view":"queue", "default_operation":"last_used",
                "show_operation_icons":true, "help_tooltips":null, "show_source_metadata":"bad"
            }
        }"#,
        )
        .unwrap();
        assert_eq!(invalid.theme(), ThemePreference::Light);
        assert_eq!(invalid.interface.startup_view, StartupView::Queue);
        assert_eq!(
            invalid.interface.default_operation,
            DefaultOperation::LastUsed
        );
        assert!(invalid.interface.show_operation_icons);
        assert_eq!(invalid.interface.help_tooltips, HelpTooltips::Default);
        assert!(invalid.interface.show_source_metadata);
        assert_eq!(invalid.initial_operation(), Operation::AudioMix);
        let malformed: AppSettings = serde_json::from_str(r#"{"interface": false}"#).unwrap();
        assert_eq!(malformed.interface, InterfaceSettings::default());
    }

    #[test]
    fn window_preferences_persist_and_clear_geometry_without_touching_other_categories() {
        use super::window::{RememberedWindow, WindowSizePreset};
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let mut settings = AppSettings::default();
        settings.set_theme(ThemePreference::Light);
        let geometry = RememberedWindow {
            display: "monitor".into(),
            x: 80,
            y: 120,
            width: 1100,
            height: 700,
        };
        settings.remember_window(geometry.clone());
        assert!(settings.remembered_window().is_none());
        settings.interface.window.remember_geometry = true;
        settings.interface.window.always_on_top = true;
        settings.interface.window.size = WindowSizePreset::Custom;
        settings.interface.window.custom_width = 950;
        settings.interface.window.custom_height = 750;
        settings.remember_window(geometry.clone());
        settings.save(&path).unwrap();
        let (mut restored, error) = AppSettings::load(&path);
        assert_eq!(error, None);
        assert_eq!(restored.remembered_window(), Some(&geometry));
        assert_eq!(restored.interface.window, settings.interface.window);
        restored.update_interface(|preferences| preferences.window.remember_geometry = false);
        restored.save(&path).unwrap();
        let (mut restored, error) = AppSettings::load(&path);
        assert_eq!(error, None);
        restored.update_interface(|preferences| preferences.window.remember_geometry = true);
        assert!(restored.remembered_window().is_none());
        assert_eq!(restored.interface.window.dimensions(), (950, 750));
        assert!(restored.interface.window.always_on_top);
        assert_eq!(restored.theme(), ThemePreference::Light);
        restored.remember_window(geometry);
        restored.update_interface(|preferences| *preferences = super::InterfaceSettings::default());
        assert_eq!(restored.interface, super::InterfaceSettings::default());
        restored.update_interface(|preferences| preferences.window.remember_geometry = true);
        assert!(restored.remembered_window().is_none());
        assert_eq!(restored.theme(), ThemePreference::Light);
    }

    #[test]
    fn invalid_window_fields_do_not_discard_other_preferences() {
        let settings: AppSettings = serde_json::from_str(
            r#"{
            "theme":"light", "interface":{"startup_view":"queue","window":{
                "remember_geometry":true,"size":"custom","custom_width":0,
                "custom_height":720,"always_on_top":"bad"}},
            "remembered_window":{"display":"monitor","x":0,"y":0,"width":0,"height":500}
        }"#,
        )
        .unwrap();
        assert_eq!(settings.theme(), ThemePreference::Light);
        assert_eq!(settings.interface.startup_view, super::StartupView::Queue);
        assert_eq!(settings.interface.window.dimensions(), (1024, 720));
        assert!(!settings.interface.window.always_on_top);
        assert!(settings.remembered_window().is_none());
    }

    #[test]
    fn optional_help_policy_distinguishes_redundant_and_explanatory_hints() {
        use super::HelpTooltips::*;
        for (policy, redundant, explanatory) in [
            (Default, true, true),
            (Reduced, false, true),
            (Off, false, false),
        ] {
            assert_eq!(policy.show(true), redundant);
            assert_eq!(policy.show(false), explanatory);
        }
    }

    #[test]
    fn window_preferences_migrate_and_round_trip() {
        use super::{WindowBackdrop, WindowCapabilities};
        let caps = WindowCapabilities {
            composition: true,
            mica: true,
            high_contrast: false,
        };
        for (explicit, opacity, enabled, expected) in [
            (None, None, false, 85),
            (None, Some(100), false, 85),
            (None, Some(99), true, 95),
            (None, Some(75), true, 75),
            (Some(false), Some(75), false, 75),
            (Some(true), Some(100), true, 95),
            (Some(true), None, true, 85),
            (Some(true), Some(59), true, 85),
            (None, Some(101), false, 85),
        ] {
            let mut json = serde_json::json!({"theme":"light", "surface_treatment":"glass", "window_blur":false});
            if let Some(v) = explicit {
                json["window_translucent"] = serde_json::json!(v);
            }
            if let Some(v) = opacity {
                json["window_opacity"] = serde_json::json!(v);
            }
            let mut settings: AppSettings = serde_json::from_value(json).unwrap();
            assert_eq!(settings.window_opacity(), expected);
            assert_eq!(
                settings.window_background(caps).mode != BackgroundMode::Opaque,
                enabled
            );
            assert_eq!(settings.theme(), ThemePreference::Light);
            settings.set_window_backdrop(WindowBackdrop::Mica);
            settings.set_contrast(40);
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("settings.json");
            settings.remember_source(&dir.path().join("clip.mp4"));
            settings.save(&path).unwrap();
            let (mut restored, error) = AppSettings::load(&path);
            assert_eq!(error, None);
            assert_eq!(restored, settings);
            let json = serde_json::to_value(&restored).unwrap();
            assert!(json.get("surface_treatment").is_none());
            assert!(json.get("window_blur").is_none());
            restored.reset_appearance();
            assert!(restored.appearance_is_default());
            assert_eq!(restored.window_opacity(), 85);
            assert_eq!(restored.effective_contrast(caps).value(), 0);
            assert_eq!(restored.source_directory(), Some(dir.path().to_owned()));
        }
    }

    #[test]
    fn window_capabilities_override_without_erasing_preferences() {
        use super::{WindowBackdrop, WindowCapabilities};
        let mut settings = AppSettings::default();
        let mut caps = WindowCapabilities {
            composition: true,
            mica: true,
            high_contrast: false,
        };
        assert_eq!(settings.window_background(caps).opacity, 100);
        settings.set_window_translucent(true);
        settings.set_window_opacity(75);
        settings.set_window_backdrop(WindowBackdrop::Mica);
        settings.set_contrast(50);
        let saved = settings.clone();
        assert_eq!(
            settings.window_background(caps),
            WindowBackground {
                opacity: 75,
                mode: BackgroundMode::Mica
            }
        );
        caps.mica = false;
        assert_eq!(
            settings.window_background(caps).mode,
            BackgroundMode::Blurred
        );
        caps.high_contrast = true;
        assert_eq!(settings.window_background(caps).opacity, 100);
        assert_eq!(settings.effective_contrast(caps).value(), 100);
        caps.composition = false;
        assert_eq!(
            settings.window_background(caps).mode,
            BackgroundMode::Opaque
        );
        caps.high_contrast = false;
        assert_eq!(settings.effective_contrast(caps).value(), 50);
        assert_eq!(settings.window_background(caps).opacity, 100);
        assert_eq!(settings, saved);
    }

    #[test]
    fn invalid_window_fields_keep_other_preferences() {
        use super::{WindowBackdrop, WindowCapabilities};
        let caps = WindowCapabilities {
            composition: true,
            mica: true,
            high_contrast: false,
        };
        for invalid in [
            serde_json::json!(null),
            serde_json::json!(101),
            serde_json::json!("bad"),
            serde_json::json!(80.5),
        ] {
            let settings: AppSettings = serde_json::from_value(serde_json::json!({"window_translucent":true, "window_opacity":invalid, "window_backdrop":invalid, "contrast":invalid, "theme":"light"})).unwrap();
            assert_eq!(settings.window_opacity(), 85);
            assert_eq!(
                settings.window_background(caps).mode,
                BackgroundMode::Blurred
            );
            assert_eq!(settings.window_backdrop(), WindowBackdrop::Blur);
            assert_eq!(settings.effective_contrast(caps).value(), 0);
            assert_eq!(settings.theme(), ThemePreference::Light);
        }
    }

    #[test]
    fn motion_preferences_persist_presets_and_reset() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        let mut settings = AppSettings::default();
        assert_eq!(settings.animation_speed(), 100);
        settings.set_reduce_motion(ReduceMotion::Always);
        assert!(!settings.appearance_is_default());
        settings.remember_source(&root.path().join("clip.mp4"));
        for speed in [50, 100, 150, 200] {
            settings.set_animation_speed(speed);
            settings.save(&path).unwrap();
            let (restored, error) = AppSettings::load(&path);
            assert_eq!(error, None);
            assert_eq!(restored, settings);
        }
        settings.set_animation_speed(75);
        settings.set_animation_speed(0);
        settings.set_animation_speed(201);
        assert_eq!(settings.animation_speed(), 200);
        assert_eq!(settings.reduce_motion(), ReduceMotion::Always);
        settings.reset_appearance();
        assert!(settings.appearance_is_default());
        assert_eq!(settings.source_directory(), Some(root.path().to_owned()));
    }

    #[test]
    fn reduce_motion_overrides_only_when_requested() {
        for system in [false, true] {
            assert_eq!(ReduceMotion::System.resolve(system), system);
            assert!(ReduceMotion::Always.resolve(system));
            assert!(!ReduceMotion::Never.resolve(system));
        }
    }

    #[test]
    fn legacy_motion_preferences_migrate_without_losing_user_intent() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        for (old, explicit, speed, motion) in [
            (0, None, 100, ReduceMotion::Always),
            (0, Some("never"), 100, ReduceMotion::Never),
            (1, None, 50, ReduceMotion::System),
            (75, None, 100, ReduceMotion::System),
            (124, None, 100, ReduceMotion::System),
            (125, Some("always"), 150, ReduceMotion::Always),
            (199, Some("invalid"), 200, ReduceMotion::System),
        ] {
            let mut json = serde_json::json!({"animation_speed":old,"theme":"light"});
            if let Some(explicit) = explicit {
                json["reduce_motion"] = serde_json::json!(explicit);
            }
            fs::write(&path, json.to_string()).unwrap();
            let (settings, error) = AppSettings::load(&path);
            assert_eq!(error, None);
            assert_eq!(settings.animation_speed(), speed);
            assert_eq!(settings.reduce_motion(), motion);
            assert_eq!(settings.theme(), ThemePreference::Light);
        }
    }

    #[test]
    fn missing_or_invalid_animation_speed_preserves_other_preferences() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        for invalid in [
            None,
            Some(serde_json::json!(-1)),
            Some(serde_json::json!(201)),
            Some(serde_json::json!(256)),
            Some(serde_json::json!(50.5)),
            Some(serde_json::json!("50")),
            Some(serde_json::json!(null)),
        ] {
            let mut json = serde_json::json!({"theme":"light", "ui_zoom":125, "corner_radius":8});
            if let Some(value) = invalid {
                json["animation_speed"] = value;
            }
            fs::write(&path, json.to_string()).unwrap();
            let (settings, error) = AppSettings::load(&path);
            assert_eq!(error, None);
            assert_eq!(settings.animation_speed(), 100);
            assert_eq!(settings.ui_zoom(), 125);
            assert_eq!(settings.corner_radius(), 8);
            assert_eq!(settings.theme(), ThemePreference::Light);
        }
    }

    #[test]
    fn density_round_trips_resets_and_defaults_without_losing_other_preferences() {
        use super::InterfaceDensity::*;
        for input in [
            serde_json::Value::Null,
            serde_json::json!("unknown"),
            serde_json::json!(7),
        ] {
            let settings: AppSettings = serde_json::from_value(serde_json::json!({
                "interface_density": input, "corner_radius": 7, "ui_zoom": 125
            }))
            .unwrap();
            assert_eq!(settings.interface_density(), Standard);
            assert_eq!(settings.corner_radius(), 7);
            assert_eq!(settings.ui_zoom(), 125);
        }
        let mut settings = AppSettings::default();
        assert_eq!(settings.interface_density(), Standard);
        for density in [Compact, Comfortable, Standard] {
            settings.set_interface_density(density);
            assert_eq!(settings.appearance_is_default(), density == Standard);
            let restored: AppSettings =
                serde_json::from_value(serde_json::to_value(&settings).unwrap()).unwrap();
            assert_eq!(restored.interface_density(), density);
        }
        settings.set_interface_density(Comfortable);
        settings.reset_appearance();
        assert_eq!(settings.interface_density(), Standard);
        assert!(settings.appearance_is_default());
    }

    #[test]
    fn corner_radius_round_trips_and_resets_independently() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        let mut settings = AppSettings::default();
        assert_eq!(settings.corner_radius(), 4);
        settings.set_corner_radius(0);
        assert!(!settings.appearance_is_default());
        settings.set_ui_zoom(125);
        settings.set_font_size(18);
        settings.remember_source(&root.path().join("clip.mp4"));
        for radius in MIN_CORNER_RADIUS..=MAX_CORNER_RADIUS {
            settings.set_corner_radius(radius);
            assert_eq!(settings.corner_radius(), radius);
        }
        settings.set_corner_radius(MAX_CORNER_RADIUS + 1);
        assert_eq!(settings.corner_radius(), MAX_CORNER_RADIUS);
        assert_eq!(settings.ui_zoom(), 125);
        assert_eq!(settings.font_size(), 18);
        settings.save(&path).unwrap();
        let (mut restored, error) = AppSettings::load(&path);
        assert_eq!(error, None);
        assert_eq!(restored, settings);
        restored.reset_appearance();
        assert_eq!(restored.corner_radius(), 4);
        assert!(restored.appearance_is_default());
        assert_eq!(restored.source_directory(), Some(root.path().to_owned()));
    }

    #[test]
    fn corner_radius_selection_follows_user_intent_and_survives_restart() {
        use super::RadiusChoice::*;
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        let mut settings = AppSettings::default();
        assert_eq!(settings.corner_radius_choice(), Soft);
        for (choice, radius) in [(Square, 0), (Soft, 4), (Rounded, 12)] {
            settings.select_corner_radius(choice);
            assert_eq!(settings.corner_radius(), radius);
            assert_eq!(settings.corner_radius_choice(), choice);
            settings.set_corner_radius(radius);
            assert_eq!(settings.corner_radius_choice(), Custom);
            settings.save(&path).unwrap();
            let (restored, error) = AppSettings::load(&path);
            assert_eq!(error, None);
            assert_eq!(restored.corner_radius_choice(), Custom);
            assert_eq!(restored.corner_radius(), radius);
        }
        for radius in [7, 0, 24, 4, 12, 18] {
            settings.set_corner_radius(radius);
            assert_eq!(settings.corner_radius(), radius);
            assert_eq!(settings.corner_radius_choice(), Custom);
        }
        settings.select_corner_radius(Soft);
        assert!(
            serde_json::to_value(&settings)
                .unwrap()
                .get("corner_radius_custom")
                .is_none()
        );
        settings.select_corner_radius(Custom);
        assert_eq!(
            serde_json::to_value(&settings).unwrap()["corner_radius_custom"],
            true
        );
        assert_eq!(settings.corner_radius(), 4);
        assert_eq!(settings.corner_radius_choice(), Custom);
        assert!(!settings.appearance_is_default());
        settings.reset_appearance();
        assert_eq!(settings.corner_radius_choice(), Soft);
        assert!(settings.appearance_is_default());
    }

    #[test]
    fn legacy_corner_radius_infers_preset_without_explicit_custom_intent() {
        use super::RadiusChoice::*;
        for (radius, expected) in [
            (0, Square),
            (4, Soft),
            (12, Rounded),
            (7, Custom),
            (24, Custom),
        ] {
            let settings: AppSettings = serde_json::from_value(serde_json::json!({
                "corner_radius": radius,
            }))
            .unwrap();
            assert_eq!(settings.corner_radius_choice(), expected);
        }
        let settings: AppSettings = serde_json::from_value(serde_json::json!({
            "corner_radius": 4, "corner_radius_custom": "invalid",
        }))
        .unwrap();
        assert_eq!(settings.corner_radius_choice(), Soft);
    }

    #[test]
    fn missing_or_invalid_corner_radius_preserves_other_preferences() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        for invalid in [
            None,
            Some(serde_json::json!(-1)),
            Some(serde_json::json!(MAX_CORNER_RADIUS + 1)),
            Some(serde_json::json!(256)),
            Some(serde_json::json!(3.5)),
            Some(serde_json::json!("4")),
            Some(serde_json::json!(null)),
        ] {
            let mut json = serde_json::json!({"theme":"light", "ui_zoom":125, "font_size":18});
            if let Some(value) = invalid {
                json["corner_radius"] = value;
            }
            fs::write(&path, json.to_string()).unwrap();
            let (settings, error) = AppSettings::load(&path);
            assert_eq!(error, None);
            assert_eq!(settings.corner_radius(), 4);
            assert_eq!(settings.ui_zoom(), 125);
            assert_eq!(settings.font_size(), 18);
            assert_eq!(settings.theme(), ThemePreference::Light);
        }
    }

    #[test]
    fn zoom_validation_persistence_and_reset_are_independent_of_font_size() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        let mut settings = AppSettings::default();
        assert_eq!(settings.ui_zoom(), 100);
        settings.set_font_size(24);
        settings.set_theme(ThemePreference::Light);
        settings.remember_source(&root.path().join("clip.mp4"));
        for zoom in (80..=150).step_by(5) {
            settings.set_ui_zoom(zoom);
            assert_eq!(settings.ui_zoom(), zoom);
            assert_eq!(settings.font_size(), 24);
        }
        for invalid in [0, 79, 81, 149, 151, 255] {
            settings.set_ui_zoom(invalid);
            assert_eq!(settings.ui_zoom(), 150);
        }
        settings.save(&path).unwrap();
        let (mut restored, error) = AppSettings::load(&path);
        assert_eq!(error, None);
        assert_eq!(restored, settings);
        restored.reset_appearance();
        assert_eq!(restored.ui_zoom(), 100);
        assert!(restored.appearance_is_default());
        assert_eq!(restored.source_directory(), Some(root.path().to_owned()));
    }

    #[test]
    fn missing_or_invalid_zoom_preserves_other_preferences() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        for invalid in [
            None,
            Some(serde_json::json!(79)),
            Some(serde_json::json!(101)),
            Some(serde_json::json!(155)),
            Some(serde_json::json!("125")),
            Some(serde_json::json!(null)),
        ] {
            let mut json = serde_json::json!({"theme":"light", "font_size":24});
            if let Some(value) = invalid {
                json["ui_zoom"] = value;
            }
            fs::write(&path, json.to_string()).unwrap();
            let (settings, error) = AppSettings::load(&path);
            assert_eq!(error, None);
            assert_eq!(settings.ui_zoom(), 100);
            assert_eq!(settings.font_size(), 24);
            assert_eq!(settings.theme(), ThemePreference::Light);
        }
    }

    #[test]
    fn content_width_preference_defaults_off_and_round_trips() {
        for json in [
            serde_json::json!({}),
            serde_json::json!({"constrain_content_width": "invalid", "font_size": 18}),
        ] {
            let settings: AppSettings = serde_json::from_value(json).unwrap();
            assert!(!settings.constrain_content_width());
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let mut settings = AppSettings::default();
        assert!(!settings.constrain_content_width());
        settings.set_constrain_content_width(true);
        assert!(!settings.appearance_is_default());
        settings.save(&path).unwrap();
        let (mut restored, error) = AppSettings::load(&path);
        assert_eq!(error, None);
        assert_eq!(restored, settings);
        assert!(restored.constrain_content_width());
        restored.set_constrain_content_width(false);
        restored.save(&path).unwrap();
        assert!(!AppSettings::load(&path).0.constrain_content_width());
        restored.set_constrain_content_width(true);
        restored.reset_appearance();
        assert!(restored.appearance_is_default());
    }

    #[test]
    fn first_launch_and_independent_directories_round_trip() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("preferences/settings.json");
        assert_eq!(AppSettings::load(&path), (AppSettings::default(), None));
        assert!(!path.exists());
        let source = root.path().join("nguồn video");
        let output = root.path().join("résultat export");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&output).unwrap();
        let mut settings = AppSettings::default();
        settings.remember_source(&source.join("clip.mp4"));
        settings.save(&path).unwrap();
        settings.remember_output(&output.join("clip.mkv"));
        settings.save(&path).unwrap();
        let (restored, error) = AppSettings::load(&path);
        assert_eq!(error, None);
        assert_eq!(restored, settings);
        assert_eq!(restored.source_directory(), Some(source.clone()));
        assert_eq!(restored.output_directory(&source), Some(output.clone()));
        let stored: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            stored,
            serde_json::json!({
                "theme": "dark",
                "dark_theme": "apollo",
                "light_theme": "apollo",
                "typeface": "Geist",
                "font_size": 14,
                "ui_zoom": 100,
                "corner_radius": 4,
                "interface_density": "standard",
                "icon_pack": "lucide",
                "animation_speed": 100,
                "reduce_motion": "system",
                "window_translucent": false,
                "window_opacity": 85,
                "window_backdrop": "blur",
                "contrast": 0,
                "interface": {
                    "startup_view": "home",
                    "default_operation": "audio_mix",
                    "show_operation_icons": false,
                    "help_tooltips": "default",
                    "show_source_metadata": true,
                    "window": {"remember_geometry": false, "size": "standard", "custom_width": 1024, "custom_height": 640, "always_on_top": false},
                },
                "last_operation": "audio_mix",
                "last_source_directory": source,
                "last_output_directory": output,
            })
        );
    }

    #[test]
    fn icon_pack_preferences_round_trip_and_reset_without_losing_other_settings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        for (id, preference) in [
            ("lucide", IconPackPreference::Lucide),
            ("tabler", IconPackPreference::Tabler),
            ("phosphor", IconPackPreference::Phosphor),
            ("iconoir", IconPackPreference::Iconoir),
            ("reicon", IconPackPreference::Reicon),
        ] {
            let mut settings = AppSettings::default();
            settings.set_icon_pack(preference);
            assert_eq!(settings.icon_pack(), preference);
            assert_eq!(
                settings.appearance_is_default(),
                preference == IconPackPreference::Lucide
            );
            settings.remember_source(&dir.path().join("clip.mp4"));
            settings.save(&path).unwrap();
            let (mut restored, error) = AppSettings::load(&path);
            assert_eq!(error, None);
            assert_eq!(restored, settings);
            let json: serde_json::Value =
                serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            assert_eq!(json["icon_pack"], id);
            restored.reset_appearance();
            assert_eq!(restored.icon_pack(), IconPackPreference::Lucide);
            assert!(restored.appearance_is_default());
            assert_eq!(restored.source_directory(), Some(dir.path().to_owned()));
        }
    }

    #[test]
    fn missing_or_invalid_icon_pack_preserves_other_preferences() {
        for value in [
            None,
            Some(serde_json::json!(null)),
            Some(serde_json::json!(42)),
            Some(serde_json::json!("unknown")),
            Some(serde_json::json!("../lucide")),
        ] {
            let mut json = serde_json::json!({"theme": "light", "font_size": 18});
            if let Some(value) = value {
                json["icon_pack"] = value;
            }
            let settings: AppSettings = serde_json::from_value(json).unwrap();
            assert_eq!(settings.icon_pack(), IconPackPreference::Lucide);
            assert_eq!(settings.theme(), ThemePreference::Light);
            assert_eq!(settings.font_size(), 18);
        }
    }

    #[test]
    fn typeface_round_trips_and_reset_preserves_directory_history() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        let mut settings = AppSettings::default();
        settings.remember_source(&root.path().join("source.mp4"));
        settings.remember_output(&root.path().join("output.mp4"));
        assert!(settings.appearance_is_default());
        settings.set_typeface(" Switzer ");
        assert_eq!(settings.typeface(), "Switzer");
        settings.set_typeface("\n");
        assert_eq!(settings.typeface(), "Switzer");
        assert!(!settings.appearance_is_default());
        settings.save(&path).unwrap();
        let (mut restored, error) = AppSettings::load(&path);
        assert_eq!(error, None);
        assert_eq!(restored, settings);
        restored.reset_appearance();
        assert!(restored.appearance_is_default());
        assert_eq!(restored.source_directory().as_deref(), Some(root.path()));
        assert_eq!(
            restored.output_directory(Path::new("missing")).as_deref(),
            Some(root.path())
        );
        restored.save(&path).unwrap();
        assert_eq!(AppSettings::load(&path), (restored, None));
    }

    #[test]
    fn font_size_accepts_only_supported_whole_pixels_and_round_trips() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        let mut settings = AppSettings::default();
        assert_eq!(settings.font_size(), 14);
        for size in 6..=72 {
            settings.set_font_size(size);
            assert_eq!(settings.font_size(), size);
        }
        for invalid in [0, 5, 73, 255] {
            settings.set_font_size(invalid);
            assert_eq!(settings.font_size(), 72);
        }
        assert!(!settings.appearance_is_default());
        settings.set_typeface("Switzer");
        settings.set_theme(ThemePreference::Light);
        settings.remember_source(&root.path().join("source.mp4"));
        settings.remember_output(&root.path().join("output.mp4"));
        settings.save(&path).unwrap();
        let (mut restored, error) = AppSettings::load(&path);
        assert_eq!(error, None);
        assert_eq!(restored, settings);
        restored.reset_appearance();
        assert_eq!(restored.font_size(), 14);
        assert!(restored.appearance_is_default());
        assert_eq!(restored.source_directory().as_deref(), Some(root.path()));
        assert_eq!(
            restored.output_directory(Path::new("missing")).as_deref(),
            Some(root.path())
        );
    }

    #[test]
    fn missing_or_invalid_font_size_preserves_other_preferences() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        for invalid in [
            None,
            Some(serde_json::json!(null)),
            Some(serde_json::json!(5)),
            Some(serde_json::json!(73)),
            Some(serde_json::json!(14.5)),
            Some(serde_json::json!("18")),
            Some(serde_json::json!(-1)),
            Some(serde_json::json!(256)),
        ] {
            let mut stored = serde_json::json!({"typeface":"Switzer", "theme":"light", "last_source_directory":root.path()});
            if let Some(invalid) = invalid {
                stored["font_size"] = invalid;
            }
            fs::write(&path, stored.to_string()).unwrap();
            let (settings, error) = AppSettings::load(&path);
            assert_eq!(error, None);
            assert_eq!(settings.font_size(), 14);
            assert_eq!(settings.typeface(), "Switzer");
            assert_eq!(settings.theme(), ThemePreference::Light);
            assert_eq!(settings.source_directory().as_deref(), Some(root.path()));
        }
    }

    #[test]
    fn invalid_typeface_does_not_discard_valid_preferences() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        for invalid in [
            serde_json::json!(null),
            serde_json::json!(42),
            serde_json::json!("  "),
            serde_json::json!("bad\u{0000}name"),
        ] {
            fs::write(&path, serde_json::json!({"typeface": invalid, "theme": "light", "last_source_directory": root.path()}).to_string()).unwrap();
            let (settings, error) = AppSettings::load(&path);
            assert_eq!(error, None);
            assert_eq!(settings.typeface(), "Geist");
            assert_eq!(settings.theme(), ThemePreference::Light);
            assert_eq!(settings.source_directory().as_deref(), Some(root.path()));
        }
    }

    #[test]
    fn missing_saved_directories_fall_back_without_mutating_the_other_history() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path();
        let settings = AppSettings {
            last_source_directory: Some(source.join("missing-source")),
            last_output_directory: Some(source.join("missing-output")),
            ..AppSettings::default()
        };
        assert_eq!(settings.source_directory(), None);
        assert_eq!(
            settings.output_directory(source),
            Some(source.to_path_buf())
        );
    }

    #[test]
    fn malformed_preferences_report_error_without_rewriting_original() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        for invalid in ["not json", r#"{"last_source_directory":42}"#] {
            fs::write(&path, invalid).unwrap();
            let (settings, error) = AppSettings::load(&path);
            assert_eq!(settings, AppSettings::default());
            assert!(error.is_some());
            assert_eq!(fs::read_to_string(&path).unwrap(), invalid);
        }
        fs::write(&path, "{}").unwrap();
        assert_eq!(AppSettings::load(&path), (AppSettings::default(), None));
    }

    #[test]
    fn failed_publish_leaves_existing_destination_and_no_temporary_files() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        fs::create_dir(&path).unwrap();
        let marker = path.join("keep");
        fs::write(&marker, b"untouched").unwrap();
        let (loaded, error) = AppSettings::load(&path);
        assert_eq!(loaded, AppSettings::default());
        assert!(error.is_some());
        let mut settings = loaded;
        settings.remember_source(&root.path().join("clip.mp4"));
        assert!(settings.save(&path).is_err());
        assert_eq!(fs::read(&marker).unwrap(), b"untouched");
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
        fs::remove_dir_all(&path).unwrap();
        settings.save(&path).unwrap();
        assert_eq!(AppSettings::load(&path), (settings, None));
    }
    #[test]
    fn theme_preference_round_trips_and_invalid_values_preserve_directory_history() {
        use super::ThemePreference;
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source");
        let output = root.path().join("output");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&output).unwrap();
        let path = root.path().join("settings.json");
        fs::write(
            &path,
            serde_json::json!({
                "last_source_directory": source,
                "last_output_directory": output,
            })
            .to_string(),
        )
        .unwrap();
        let (settings, error) = AppSettings::load(&path);
        assert_eq!(error, None);
        assert_eq!(settings.theme(), ThemePreference::Dark);
        assert_eq!(settings.source_directory(), Some(source.clone()));
        assert_eq!(settings.output_directory(root.path()), Some(output.clone()));

        fs::write(
            &path,
            serde_json::json!({
                "theme": "light",
                "last_source_directory": source,
                "last_output_directory": output,
            })
            .to_string(),
        )
        .unwrap();
        let (settings, error) = AppSettings::load(&path);
        assert_eq!(error, None);
        assert_eq!(settings.theme(), ThemePreference::Light);
        assert_eq!(settings.source_directory(), Some(source.clone()));
        assert_eq!(settings.output_directory(root.path()), Some(output.clone()));

        fs::write(
            &path,
            serde_json::json!({
                "theme": "ultraviolet",
                "last_source_directory": source,
                "last_output_directory": output,
            })
            .to_string(),
        )
        .unwrap();
        let (settings, error) = AppSettings::load(&path);
        assert_eq!(error, None);
        assert_eq!(settings.theme(), ThemePreference::Dark);
        assert_eq!(settings.source_directory(), Some(source.clone()));
        assert_eq!(settings.output_directory(root.path()), Some(output.clone()));

        fs::write(
            &path,
            serde_json::json!({
                "theme": 42,
                "last_source_directory": source,
                "last_output_directory": output,
            })
            .to_string(),
        )
        .unwrap();
        let (settings, error) = AppSettings::load(&path);
        assert_eq!(error, None);
        assert_eq!(settings.theme(), ThemePreference::Dark);
        assert_eq!(settings.source_directory(), Some(source.clone()));
        assert_eq!(settings.output_directory(root.path()), Some(output.clone()));

        let mut settings = settings;
        settings.set_theme(ThemePreference::System);
        settings.save(&path).unwrap();
        assert_eq!(AppSettings::load(&path), (settings, None));
    }

    #[test]
    fn resetting_appearance_keeps_remembered_directories() {
        use super::ThemePreference;
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source");
        let output = root.path().join("output");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&output).unwrap();
        let mut settings = AppSettings::default();
        settings.remember_source(&source.join("clip.mkv"));
        settings.remember_output(&output.join("clip.mp4"));
        settings.set_theme(ThemePreference::Light);
        settings.reset_appearance();
        assert_eq!(settings.theme(), ThemePreference::Dark);
        assert_eq!(settings.source_directory(), Some(source));
        assert_eq!(settings.output_directory(root.path()), Some(output));
    }
}

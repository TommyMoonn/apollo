//! Semantic roles for GPUI. The retained egui views still use `theme` and `fonts`.

#[cfg(any(windows, test))]
use crate::settings::ThemePreference;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    pub background: u32,
    pub foreground: u32,
}

impl Palette {
    pub const DARK: Self = Self {
        background: 0x000000ff,
        foreground: 0xffffffff,
    };
    pub const LIGHT: Self = Self {
        background: 0xffffffff,
        foreground: 0x000000ff,
    };

    #[cfg(any(windows, test))]
    pub(crate) const fn resolve(preference: ThemePreference, system_is_light: bool) -> Self {
        match preference {
            ThemePreference::Dark => Self::DARK,
            ThemePreference::Light => Self::LIGHT,
            ThemePreference::System if system_is_light => Self::LIGHT,
            ThemePreference::System => Self::DARK,
        }
    }

    const fn ink(self, alpha: u8) -> u32 {
        (self.foreground & 0xffffff00) | alpha as u32
    }

    pub const fn secondary(self) -> u32 {
        self.ink(168)
    }
    pub const fn faint(self) -> u32 {
        self.ink(122)
    }
    pub const fn separator(self) -> u32 {
        self.ink(46)
    }
    pub const fn border(self) -> u32 {
        self.ink(77)
    }
    pub const fn hover(self) -> u32 {
        self.ink(14)
    }
    pub const fn pressed(self) -> u32 {
        self.ink(28)
    }
    pub const fn disabled(self) -> u32 {
        self.ink(87)
    }
    pub const fn primary_hover(self) -> u32 {
        self.ink(224)
    }
    pub const fn primary_pressed(self) -> u32 {
        self.ink(194)
    }
}

pub const DESTRUCTIVE_BORDER: u32 = 0x7e3030ff;
pub const STATUS_POSITIVE: u32 = 0x16a34aff;
pub const STATUS_NEGATIVE: u32 = 0xdc2626ff;
pub const STATUS_PENDING: u32 = 0xb7791fff;
pub const FONT_FAMILY: &str = crate::settings::DEFAULT_TYPEFACE;
pub const WORDMARK_FAMILY: &str = "Fira Code";

// Apollo has one GPUI window on its foreground thread. The derived family lives
// here with its role definitions so stateless controls, deferred overlays, and
// their width measurements use the same value. Preferences remain in AppSettings.
use std::sync::{Arc, LazyLock};
static DEFAULT_FAMILY: LazyLock<Arc<str>> = LazyLock::new(|| FONT_FAMILY.into());
static BRAND_FAMILY: LazyLock<Arc<str>> = LazyLock::new(|| WORDMARK_FAMILY.into());

#[cfg(any(windows, test))]
thread_local! {
    static EFFECTIVE_FONT_SIZE: std::cell::Cell<u8> = const { std::cell::Cell::new(crate::settings::DEFAULT_FONT_SIZE) };
    static EFFECTIVE_TYPEFACE: std::cell::RefCell<Arc<str>> =
        std::cell::RefCell::new(Arc::clone(&DEFAULT_FAMILY));
}

pub fn effective_typeface() -> Arc<str> {
    #[cfg(any(windows, test))]
    {
        EFFECTIVE_TYPEFACE.with(|family| family.borrow().clone())
    }
    #[cfg(not(any(windows, test)))]
    {
        Arc::clone(&DEFAULT_FAMILY)
    }
}

#[cfg(any(windows, test))]
fn set_effective_typeface(family: &str) {
    EFFECTIVE_TYPEFACE.with(|current| *current.borrow_mut() = family.into());
}

#[cfg(any(windows, test))]
pub(super) fn apply_font_size(size: u8) {
    EFFECTIVE_FONT_SIZE.with(|current| current.set(size));
}

fn font_scale() -> f32 {
    #[cfg(any(windows, test))]
    {
        EFFECTIVE_FONT_SIZE
            .with(|size| f32::from(size.get()) / f32::from(crate::settings::DEFAULT_FONT_SIZE))
    }
    #[cfg(not(any(windows, test)))]
    {
        1.
    }
}

/// A UI family must provide all three upright role weights; do not mix faces
/// from different families or silently accept nearest-weight substitution.
#[cfg(any(windows, test))]
fn resolve_typeface(requested: &str, mut exact_face: impl FnMut(&str, u16) -> bool) -> &str {
    if requested == FONT_FAMILY
        || (requested != WORDMARK_FAMILY
            && [400, 500, 600]
                .into_iter()
                .all(|weight| exact_face(requested, weight)))
    {
        requested
    } else {
        FONT_FAMILY
    }
}

#[cfg(windows)]
pub(super) fn apply_typeface(requested: &str, text: &gpui::TextSystem) {
    let effective = resolve_typeface(requested, |family, weight| {
        // GPUI's Windows backend uses DirectWrite's first matching face. Its public
        // font ID API detects absent families but does not expose actual face
        // weight or simulation flags. Verify those with the same native matcher.
        exact_windows_face(family, weight) && gpui_resolves_face(text, family, weight)
    });
    set_effective_typeface(effective);
}

#[cfg(windows)]
pub(super) fn gpui_resolves_face(text: &gpui::TextSystem, family: &str, weight: u16) -> bool {
    let font = font_for_family(family, weight, weight == 500);
    let id = text.resolve_font(&font);
    text.get_font_for_id(id).is_some_and(|resolved| {
        resolved.family.as_str() == family && resolved.weight == font.weight
    })
}

#[cfg(windows)]
fn exact_windows_face(family: &str, weight: u16) -> bool {
    use windows::{Win32::Graphics::DirectWrite::*, core::HSTRING};
    let check = || -> windows::core::Result<bool> {
        // Use the same collection options and matching parameters as pinned GPUI.
        let factory: IDWriteFactory5 = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
        let mut collection = None;
        unsafe { factory.GetSystemFontCollection(false, &mut collection, true)? };
        let Some(collection) = collection else {
            return Ok(false);
        };
        let set = unsafe { collection.GetFontSet()? };
        let matched = unsafe {
            set.GetMatchingFonts(
                &HSTRING::from(family),
                DWRITE_FONT_WEIGHT(i32::from(weight)),
                DWRITE_FONT_STRETCH_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
            )?
        };
        for index in 0..unsafe { matched.GetFontCount() } {
            let Ok(face) = (unsafe {
                matched
                    .GetFontFaceReference(index)
                    .and_then(|reference| reference.CreateFontFace())
            }) else {
                continue;
            };
            return Ok(unsafe {
                face.GetWeight() == DWRITE_FONT_WEIGHT(i32::from(weight))
                    && face.GetStyle() == DWRITE_FONT_STYLE_NORMAL
                    && face.GetSimulations() == DWRITE_FONT_SIMULATIONS_NONE
            });
        }
        Ok(false)
    };
    check().unwrap_or(false)
}

/// Default typography roles at 100% UI zoom. Native chrome is OS-owned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextRole {
    Wordmark,
    PageTitle,
    SectionHeading,
    Body,
    Control,
    Status,
    Secondary,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Typography {
    pub family: std::sync::Arc<str>,
    pub weight: u16,
    pub size: f32,
    pub line_height: f32,
    pub tabular_numbers: bool,
}

impl TextRole {
    pub fn resolve(self) -> Typography {
        let (family, weight, size, line_height, tabular_numbers) = match self {
            Self::Wordmark => (WORDMARK_FAMILY, 400, 26., 32., false),
            Self::PageTitle => (FONT_FAMILY, 600, 20., 26., false),
            Self::SectionHeading => (FONT_FAMILY, 600, 14., 20., false),
            Self::Body => (FONT_FAMILY, 400, 14., 20., false),
            Self::Control | Self::Status => (FONT_FAMILY, 500, 14., 20., true),
            Self::Secondary => (FONT_FAMILY, 400, 12., 16., false),
        };
        let scale = if self == Self::Wordmark {
            1.
        } else {
            font_scale()
        };
        Typography {
            family: if family == WORDMARK_FAMILY {
                std::sync::Arc::clone(&BRAND_FAMILY)
            } else {
                effective_typeface()
            },
            weight,
            size: size * scale,
            line_height: line_height * scale,
            tabular_numbers,
        }
    }

    #[cfg(windows)]
    pub fn apply<E: gpui::Styled>(self, element: E) -> E {
        let typography = self.resolve();
        element
            .font(typography.font())
            .text_size(gpui::px(typography.size))
            .line_height(gpui::px(typography.line_height))
    }
}

#[cfg(windows)]
impl Typography {
    /// Use the same requested face and fallback chain for shaping and painting.
    pub fn font(&self) -> gpui::Font {
        font_for_family(self.family.as_ref(), self.weight, self.tabular_numbers)
    }
}

#[cfg(windows)]
fn font_for_family(
    family: impl Into<gpui::SharedString>,
    weight: u16,
    tabular_numbers: bool,
) -> gpui::Font {
    let mut font = gpui::font(family);
    font.weight = gpui::FontWeight(f32::from(weight));
    if tabular_numbers {
        // Keep counters stable without changing the typeface or shaping digits ourselves.
        static TABULAR: std::sync::LazyLock<gpui::FontFeatures> = std::sync::LazyLock::new(|| {
            gpui::FontFeatures(std::sync::Arc::new(vec![("tnum".into(), 1)]))
        });
        font.features = TABULAR.clone();
    }
    font.fallbacks = Some(gpui::FontFallbacks::from_fonts(vec![
        "Segoe UI".into(),
        "Segoe UI Symbol".into(),
    ]));
    font
}

pub const SPINNER_CYCLE_MS: u64 = 900;

/// Logical geometry in pixels; GPUI handles display scaling. Font size changes typography only.
#[derive(Clone, Copy, Debug)]
pub struct Metrics {
    pub inset: f32,
    pub tight: f32,
    pub compact: f32,
    pub related: f32,
    pub focal: f32,
    pub section: f32,
    pub spacious: f32,
    pub action_inset: f32,
    pub action_gap: f32,
    pub primary_height: f32,
    pub compact_height: f32,
    pub row_height: f32,
    pub radius: f32,
    pub rule: f32,
    pub focus_width: f32,
    pub focus_offset: f32,
    pub icon_size: f32,
    pub spinner_size: f32,
    pub progress_height: f32,
    pub header_identity_min_width: f32,
    pub state_content_max_width: f32,
    pub state_icon_size: f32,
}

pub const METRICS: Metrics = Metrics {
    inset: 28.,
    tight: 4.,
    compact: 7.,
    related: 11.,
    focal: 18.,
    section: 24.,
    spacious: 40.,
    action_inset: 10.,
    action_gap: 8.,
    primary_height: 31.,
    compact_height: 30.,
    row_height: 34.,
    radius: 4.,
    rule: 1.,
    focus_width: 2.,
    focus_offset: 2.,
    icon_size: 12.,
    spinner_size: 16.,
    progress_height: 30.,
    header_identity_min_width: 160.,
    state_content_max_width: 420.,
    state_icon_size: 24.,
};

pub const SURFACE_MOTION_MS: u64 = 120;
pub const DETAIL_MOTION_MS: u64 = 110;
pub const HOVER_MOTION_MS: u64 = 85;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_resolution_respects_explicit_and_system_preferences() {
        assert_eq!(Palette::resolve(ThemePreference::Dark, true), Palette::DARK);
        assert_eq!(
            Palette::resolve(ThemePreference::Light, false),
            Palette::LIGHT
        );
        assert_eq!(
            Palette::resolve(ThemePreference::System, true),
            Palette::LIGHT
        );
        assert_eq!(
            Palette::resolve(ThemePreference::System, false),
            Palette::DARK
        );
    }

    #[test]
    fn typography_resolves_the_default_role_contract() {
        for (role, family, weight, size, line_height, tabular_numbers) in [
            (TextRole::Wordmark, "Fira Code", 400, 26., 32., false),
            (TextRole::PageTitle, "Geist", 600, 20., 26., false),
            (TextRole::SectionHeading, "Geist", 600, 14., 20., false),
            (TextRole::Body, "Geist", 400, 14., 20., false),
            (TextRole::Control, "Geist", 500, 14., 20., true),
            (TextRole::Status, "Geist", 500, 14., 20., true),
            (TextRole::Secondary, "Geist", 400, 12., 16., false),
        ] {
            assert_eq!(
                role.resolve(),
                Typography {
                    family: family.into(),
                    weight,
                    size,
                    line_height,
                    tabular_numbers,
                }
            );
        }
    }

    #[test]
    fn unavailable_or_incomplete_family_falls_back_as_a_unit() {
        assert_eq!(resolve_typeface("Geist", |_, _| false), "Geist");
        assert_eq!(resolve_typeface("Installed", |_, _| true), "Installed");
        assert_eq!(resolve_typeface(WORDMARK_FAMILY, |_, _| true), FONT_FAMILY);
        assert_eq!(resolve_typeface("Missing", |_, _| false), "Geist");
        assert_eq!(
            resolve_typeface("Regular only", |_, weight| weight == 400),
            "Geist"
        );
        assert_eq!(
            resolve_typeface("No medium", |_, weight| weight != 500),
            "Geist"
        );
        assert_eq!(
            resolve_typeface("No semibold", |_, weight| weight != 600),
            "Geist"
        );
    }

    #[test]
    fn effective_family_applies_to_all_roles_except_the_fixed_brand() {
        let before = effective_typeface();
        set_effective_typeface("Installed");
        let roles = [
            TextRole::PageTitle,
            TextRole::SectionHeading,
            TextRole::Body,
            TextRole::Control,
            TextRole::Status,
            TextRole::Secondary,
        ];
        let applied = roles.map(TextRole::resolve);
        let brand = TextRole::Wordmark.resolve();
        set_effective_typeface(&before);
        for (role, typography) in roles.into_iter().zip(applied) {
            let baseline = role.resolve();
            assert_eq!(&*typography.family, "Installed");
            assert_eq!(typography.weight, baseline.weight);
            assert_eq!(typography.size, baseline.size);
            assert_eq!(typography.line_height, baseline.line_height);
            assert_eq!(typography.tabular_numbers, baseline.tabular_numbers);
        }
        assert_eq!(brand, TextRole::Wordmark.resolve());
        assert_eq!(&*brand.family, "Fira Code");
    }

    #[test]
    fn font_size_scales_non_brand_roles_without_changing_family_or_weight() {
        let roles = [
            TextRole::Wordmark,
            TextRole::PageTitle,
            TextRole::SectionHeading,
            TextRole::Body,
            TextRole::Control,
            TextRole::Status,
            TextRole::Secondary,
        ];
        set_effective_typeface("Installed");
        let baseline = roles.map(TextRole::resolve);
        for size in [6, 14, 24, 72] {
            apply_font_size(size);
            for (role, base) in roles.into_iter().zip(&baseline) {
                let actual = role.resolve();
                let scale = if role == TextRole::Wordmark {
                    1.
                } else {
                    f32::from(size) / 14.
                };
                assert_eq!(actual.family, base.family);
                assert_eq!(actual.weight, base.weight);
                assert_eq!(actual.tabular_numbers, base.tabular_numbers);
                assert!((actual.size - base.size * scale).abs() < 0.001);
                assert!((actual.line_height - base.line_height * scale).abs() < 0.001);
            }
        }
        apply_font_size(14);
        set_effective_typeface(FONT_FAMILY);
    }

    fn luminance(value: f64) -> f64 {
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    }

    fn composite(ink: u32, background: u32) -> f64 {
        let alpha = f64::from(ink & 255) / 255.;
        let gray = |color: u32| f64::from((color >> 24) & 255) / 255.;
        luminance(gray(ink) * alpha + gray(background) * (1. - alpha))
    }

    #[test]
    fn essential_labels_keep_normal_text_contrast_in_both_palettes() {
        for palette in [Palette::DARK, Palette::LIGHT] {
            let background = composite(palette.background, palette.background);
            let contrast = |a: f64, b: f64| (a.max(b) + 0.05) / (a.min(b) + 0.05);
            assert!(
                contrast(
                    composite(palette.secondary(), palette.background),
                    background
                ) >= 4.5
            );
            for fill in [palette.background, palette.hover(), palette.pressed()] {
                assert!(
                    contrast(
                        composite(palette.foreground, palette.background),
                        composite(fill, palette.background)
                    ) >= 4.5
                );
            }
            for fill in [
                palette.foreground,
                palette.primary_hover(),
                palette.primary_pressed(),
            ] {
                assert!(contrast(composite(fill, palette.background), background) >= 4.5);
            }
        }
    }
}

//! Semantic roles for GPUI.

use app_core::settings::ThemePolarity;

#[cfg(any(windows, test))]
pub mod themes;

/// Theme-independent reference scene: the same desktop must be visible behind
/// each material preview, regardless of the active application palette.
#[cfg(windows)]
pub mod material_preview_colors {
    pub const WALLPAPER_START: u32 = 0x303030ff;
    pub const WALLPAPER_END: u32 = 0x777777ff;
    pub const CONTENT_LIGHT: u32 = 0xb0b0b0d0;
    pub const CONTENT_DARK: u32 = 0x181818b0;
}

/// Semantic colors are resolved once for each surface. Light is not an inversion
/// of dark: controls, popovers and interaction states have their own neutral fills.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    polarity: ThemePolarity,
    pub primary: u32,
    pub primary_foreground: u32,
    pub progress: u32,
    control_hover: u32,
    control_pressed: u32,
    modal_scrim: u32,
    pub background: u32,
    pub foreground: u32,
    pub control: u32,
    pub popover: u32,
    pub caption_separator: u32,
    pub selection: u32,
    secondary: u32,
    faint: u32,
    separator: u32,
    track: u32,
    border: u32,
    hover: u32,
    pressed: u32,
    disabled: u32,
    primary_hover: u32,
    primary_pressed: u32,
    pub destructive_border: u32,
    pub status_positive: u32,
    pub status_negative: u32,
    pub status_pending: u32,
}

impl Palette {
    pub const DARK: Self = Self {
        polarity: ThemePolarity::Dark,
        primary: 0xf2f2f2ff,
        primary_foreground: 0x000000ff,
        progress: 0xf2f2f2ff,
        control_hover: 0xffffff0e,
        control_pressed: 0xffffff1c,
        modal_scrim: 0x00000099,
        background: 0x000000ff,
        foreground: 0xf2f2f2ff,
        control: 0x000000ff,
        popover: 0x000000ff,
        caption_separator: 0xffffff2e,
        selection: 0xffffff4d,
        secondary: 0xffffffa8,
        faint: 0xffffff7a,
        separator: 0xffffff2e,
        track: 0xffffff2e,
        border: 0xffffff4d,
        hover: 0xffffff0e,
        pressed: 0xffffff1c,
        disabled: 0xffffff57,
        primary_hover: 0xf2f2f2e0,
        primary_pressed: 0xf2f2f2c2,
        destructive_border: 0x7e3030ff,
        status_positive: 0x16a34aff,
        status_negative: 0xdc2626ff,
        status_pending: 0xb7791fff,
    };
    pub const LIGHT: Self = Self {
        polarity: ThemePolarity::Light,
        primary: 0x171717ff,
        primary_foreground: 0xfafafaff,
        progress: 0x171717ff,
        control_hover: 0xe8e8e8ff,
        control_pressed: 0xdcdcdcff,
        modal_scrim: 0x17171759,
        background: 0xfafafaff,
        foreground: 0x171717ff,
        control: 0xf5f5f5ff,
        popover: 0xffffffff,
        caption_separator: 0x17171729,
        selection: 0x17171720,
        secondary: 0x5e5e5eff,
        faint: 0x737373ff,
        separator: 0x17171720,
        track: 0x17171740,
        border: 0x17171740,
        hover: 0x1717170e,
        pressed: 0x1717171a,
        disabled: 0xa3a3a3ff,
        primary_hover: 0x303030ff,
        primary_pressed: 0x454545ff,
        destructive_border: 0xb91c1cff,
        status_positive: 0x15803dff,
        status_negative: 0xb91c1cff,
        status_pending: 0xa16207ff,
    };

    #[cfg(any(windows, test))]
    pub(crate) const fn builtin(polarity: ThemePolarity) -> Self {
        match polarity {
            ThemePolarity::Dark => Self::DARK,
            ThemePolarity::Light => Self::LIGHT,
        }
    }

    /// The workspace backing uses the exact requested alpha. Layered surfaces resolve separately.
    #[cfg(any(windows, test))]
    pub fn workspace_background(self, opacity: u8) -> u32 {
        let alpha = (u32::from(opacity) * 255 + 50) / 100;
        (self.background & 0xffffff00) | alpha.min(255)
    }

    /// Adjust text and status contrast for the workspace's native backing.
    /// Filled control opacity is resolved only by `for_window`.
    #[cfg(any(windows, test))]
    fn with_window_contrast(mut self, theme: Self, opacity: u8, target: f64) -> Self {
        if opacity >= 100 {
            return self;
        }
        if self.polarity == ThemePolarity::Dark {
            // Keep secondary ink visibly quieter than foreground on glass.
            // Resolve alpha against the theme backing first; only strengthen
            // it when the brightest possible desktop reduces normal contrast.
            let ink = composite(self.secondary, self.background);
            let backing = composite(self.workspace_background(opacity), 0xffffffff);
            self.secondary = strengthen(ink, self.foreground, &[backing], target);
            return self;
        }

        let opacity = opacity.clamp(app_core::settings::MIN_WINDOW_OPACITY, 100);
        // Darken semantic text progressively against a darker blurred desktop.
        // Do not fade foreground text or change the user's actual backing alpha.
        let strength =
            f32::from(100 - opacity) / f32::from(100 - app_core::settings::MIN_WINDOW_OPACITY);
        let darken = |color, original, builtin, target| {
            // Preserve the exact built-in glass treatment. Custom colors darken
            // toward black instead of turning into the built-in hue.
            if original == builtin {
                mix_rgb(color, target, strength)
            } else {
                mix_rgb(color, 0x000000ff, strength * 0.65)
            }
        };
        self.secondary = darken(
            self.secondary,
            theme.secondary,
            Self::LIGHT.secondary,
            0x1c1c1cff,
        );
        self.faint = darken(self.faint, theme.faint, Self::LIGHT.faint, 0x353535ff);
        self.disabled = darken(
            self.disabled,
            theme.disabled,
            Self::LIGHT.disabled,
            0x646464ff,
        );
        self.status_positive = darken(
            self.status_positive,
            theme.status_positive,
            Self::LIGHT.status_positive,
            0x114627ff,
        );
        self.status_negative = darken(
            self.status_negative,
            theme.status_negative,
            Self::LIGHT.status_negative,
            0x781212ff,
        );
        self.status_pending = darken(
            self.status_pending,
            theme.status_pending,
            Self::LIGHT.status_pending,
            0x5c300cff,
        );
        self
    }

    /// Resolve theme contrast first; workspace alpha is owned solely by the window.
    #[cfg(any(windows, test))]
    pub fn for_window(
        self,
        background: app_core::settings::WindowBackground,
        level: app_core::settings::ContrastLevel,
    ) -> Self {
        let adjusted = self.with_contrast(level);
        if background.mode == app_core::settings::BackgroundMode::Opaque {
            return adjusted;
        }
        let target = level.target();
        let opacity = background.opacity;
        let mut palette = adjusted.with_window_contrast(self, opacity, target);
        let fills = [
            self.control,
            composite(self.control_hover, self.control),
            composite(self.control_pressed, self.control),
        ];
        let ramp = (f32::from(100 - opacity) / 10.).min(1.);
        let tinted = (255. * (1. - 0.4 * ramp)).round() as u32;
        let candidates = [tinted, (tinted + 255) / 2, 255];
        // When the target rises, the normal and interaction surfaces must all
        // remain readable even at the opaque fallback.
        if level.value() > 0 {
            let surfaces = [
                fills[0],
                fills[1],
                fills[2],
                composite(palette.hover, fills[0]),
                composite(palette.pressed, fills[0]),
                composite(palette.selection, fills[0]),
            ];
            let pole = if self.polarity == ThemePolarity::Dark {
                0xffffffff
            } else {
                0x000000ff
            };
            palette.foreground = strengthen(palette.foreground, pole, &surfaces, target);
            palette.secondary =
                strengthen(palette.secondary, palette.foreground, &surfaces, target);
        }
        let readable = |alpha| {
            [0x000000ff, 0xffffffff].into_iter().all(|desktop| {
                let backing = composite(self.workspace_background(opacity), desktop);
                let [normal, hover, pressed] =
                    fills.map(|fill| composite((fill & 0xffffff00) | alpha, backing));
                let readable = |surface| {
                    contrast(palette.foreground, surface) >= target
                        && contrast(palette.secondary, surface) >= target
                };
                // Filled hover/pressed states replace the normal fill.
                // Quiet children instead overlay the ordinary surface.
                [
                    normal,
                    hover,
                    pressed,
                    composite(palette.hover, normal),
                    composite(palette.pressed, normal),
                ]
                .into_iter()
                .all(readable)
                    && contrast(palette.foreground, composite(palette.selection, normal)) >= target
            })
        };
        let alpha = candidates
            .iter()
            .copied()
            .find(|alpha| *alpha == 255 || readable(*alpha))
            .unwrap_or(255);
        [
            palette.control,
            palette.control_hover,
            palette.control_pressed,
        ] = fills.map(|fill| (fill & 0xffffff00) | alpha);

        // Primary action states must not inherit the desktop through glass.
        palette.primary_hover = composite(self.primary_hover, self.background);
        palette.primary_pressed = composite(self.primary_pressed, self.background);
        palette
    }

    #[cfg(any(windows, test))]
    fn with_contrast(mut self, level: app_core::settings::ContrastLevel) -> Self {
        if level.value() == 0 {
            return self;
        }
        let t = f32::from(level.value()) / 100.;
        let target = level.target();
        let pole = if self.polarity == ThemePolarity::Dark {
            0xffffffff
        } else {
            0x000000ff
        };
        let surfaces = [self.background, composite(self.control, self.background)];
        self.foreground = strengthen(self.foreground, pole, &surfaces, target);
        self.faint = strengthen(self.faint, self.foreground, &surfaces, target);
        self.disabled = strengthen(
            self.disabled,
            self.foreground,
            &surfaces,
            3. + 1.5 * f64::from(t),
        );
        // Keep supporting text quieter than secondary ink when the foreground
        // offers enough headroom. Never darken/lighten the quieter role merely
        // to create separation at the expense of its readability.
        let minimum_ratio = |ink| {
            surfaces
                .iter()
                .map(|surface| contrast(ink, *surface))
                .fold(f64::INFINITY, f64::min)
        };
        let secondary_target =
            target.max(minimum_ratio(self.faint).max(minimum_ratio(self.disabled)) + 0.35);
        self.secondary = strengthen(self.secondary, self.foreground, &surfaces, secondary_target);
        let boost = |color: u32| {
            (color & 0xffffff00)
                | ((color & 255) as f32 + (255 - (color & 255)) as f32 * t).round() as u32
        };
        self.border = boost(self.border);
        self.separator = boost(self.separator);
        self.track = boost(self.track);
        for status in [
            &mut self.status_positive,
            &mut self.status_negative,
            &mut self.status_pending,
        ] {
            *status = strengthen(*status, pole, &[self.background], target);
        }
        self
    }

    /// Light chrome inherits the already-painted workspace backing instead of
    /// covering the glass with a second opaque strip. Keep dark chrome opaque.
    pub const fn chrome_fill(self) -> u32 {
        if matches!(self.polarity, ThemePolarity::Light) {
            0
        } else {
            self.background
        }
    }

    pub const fn modal_scrim(self) -> u32 {
        self.modal_scrim
    }

    /// Filled controls and quiet overlays have independent semantic colors.
    pub const fn control_hover(self) -> u32 {
        self.control_hover
    }

    pub const fn control_pressed(self) -> u32 {
        self.control_pressed
    }

    pub const fn track(self) -> u32 {
        self.track
    }

    pub const fn secondary(self) -> u32 {
        self.secondary
    }

    pub const fn faint(self) -> u32 {
        self.faint
    }

    pub const fn separator(self) -> u32 {
        self.separator
    }

    /// Decorative section boundaries are quieter than ordinary separators.
    /// Preserve the resolved hue and converge on the full separator at maximum contrast.
    #[cfg(any(windows, test))]
    pub const fn section_separator(self) -> u32 {
        let alpha = self.separator & 255;
        (self.separator & !255) | (alpha * (255 + alpha) / 510)
    }

    pub const fn border(self) -> u32 {
        self.border
    }

    pub const fn hover(self) -> u32 {
        self.hover
    }

    /// Preview samples are quiet layers, not filled control interaction states.
    /// The overlay remains visible over both an idle card and its hover wash.
    #[cfg(any(windows, test))]
    pub const fn preview_sample_fill(self) -> u32 {
        self.hover()
    }

    pub const fn pressed(self) -> u32 {
        self.pressed
    }

    /// Persistent choice feedback is stronger than a momentary press, without
    /// changing the pressed token, control alpha, or a custom theme's ink.
    #[cfg(any(windows, test))]
    pub fn choice_fill(self, quiet: bool) -> u32 {
        let pressed = if quiet {
            self.pressed()
        } else {
            self.control_pressed()
        };
        let candidate = if quiet || (pressed & 255) < (self.control & 255) {
            // The built-in dark opaque theme also represents filled pressed
            // states as foreground overlays, rather than complete surfaces.
            (pressed & 0xffffff00) | ((pressed & 255) + 16).min(255)
        } else {
            mix_rgb(pressed, self.foreground, 0.065)
        };
        // Keep the stronger fill only where it preserves readable labels, and
        // do not reduce an existing 7:1 ratio below that threshold.
        let surfaces = [
            self.background,
            composite(self.control, self.background),
            self.popover,
        ];
        if surfaces.into_iter().all(|surface| {
            let before = contrast(self.foreground, composite(pressed, surface));
            let after = contrast(self.foreground, composite(candidate, surface));
            after >= before.clamp(4.5, 7.)
        }) {
            candidate
        } else {
            pressed
        }
    }

    pub const fn disabled(self) -> u32 {
        self.disabled
    }

    pub const fn primary_hover(self) -> u32 {
        self.primary_hover
    }

    pub const fn primary_pressed(self) -> u32 {
        self.primary_pressed
    }
}

/// Find the least change toward the readable endpoint. Resolve alpha against
/// the first surface only when the existing ink does not already meet the target.
#[cfg(any(windows, test))]
fn strengthen(ink: u32, pole: u32, surfaces: &[u32], target: f64) -> u32 {
    let readable = |color| {
        surfaces
            .iter()
            .all(|surface| contrast(color, *surface) >= target)
    };
    if readable(ink) {
        return ink;
    }
    let ink = composite(ink, surfaces[0]);
    if readable(ink) {
        return ink;
    }
    let pole = pole | 255;
    if !readable(pole) {
        return pole;
    }
    let mut low = 0.;
    let mut high = 1.;
    for _ in 0..8 {
        let mid = (low + high) / 2.;
        if readable(mix_rgb(ink, pole, mid)) {
            high = mid;
        } else {
            low = mid;
        }
    }
    mix_rgb(ink, pole, high)
}

#[cfg(any(windows, test))]
fn mix_rgb(from: u32, to: u32, strength: f32) -> u32 {
    [24, 16, 8].into_iter().fold(from & 255, |color, shift| {
        let a = ((from >> shift) & 255) as f32;
        let b = ((to >> shift) & 255) as f32;
        color | (((a + (b - a) * strength).round() as u32) << shift)
    })
}

#[cfg(any(windows, test))]
fn composite(ink: u32, background: u32) -> u32 {
    let alpha = f64::from(ink & 255) / 255.;
    [24, 16, 8].into_iter().fold(255, |color, shift| {
        let channel = |rgba: u32| f64::from((rgba >> shift) & 255);
        let mixed = channel(ink) * alpha + channel(background) * (1. - alpha);
        color | ((mixed.round() as u32) << shift)
    })
}

#[cfg(any(windows, test))]
fn luminance(color: u32) -> f64 {
    let linear = |shift: u32| {
        let value = f64::from((color >> shift) & 255) / 255.;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(24) + 0.7152 * linear(16) + 0.0722 * linear(8)
}

#[cfg(any(windows, test))]
fn contrast(foreground: u32, background: u32) -> f64 {
    let a = luminance(composite(foreground, background));
    let b = luminance(background);
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

pub const FONT_FAMILY: &str = app_core::settings::DEFAULT_TYPEFACE;
pub const WORDMARK_FAMILY: &str = "Fira Code";

// Apollo has one GPUI window on its foreground thread. The derived family lives
// here with its role definitions so stateless controls, deferred overlays, and
// their width measurements use the same value. Preferences remain in AppSettings.
use std::sync::{Arc, LazyLock};
static DEFAULT_FAMILY: LazyLock<Arc<str>> = LazyLock::new(|| FONT_FAMILY.into());
static BRAND_FAMILY: LazyLock<Arc<str>> = LazyLock::new(|| WORDMARK_FAMILY.into());

#[cfg(any(windows, test))]
thread_local! {
    static EFFECTIVE_MOTION: std::cell::Cell<MotionPolicy> = const { std::cell::Cell::new(MotionPolicy::resolve(app_core::settings::DEFAULT_ANIMATION_SPEED, false)) };
    static EFFECTIVE_DENSITY: std::cell::Cell<app_core::settings::InterfaceDensity> = const { std::cell::Cell::new(app_core::settings::InterfaceDensity::Standard) };
    static EFFECTIVE_CORNER_RADIUS: std::cell::Cell<u8> = const { std::cell::Cell::new(app_core::settings::DEFAULT_CORNER_RADIUS) };
    static CONSTRAIN_CONTENT_WIDTH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static EFFECTIVE_UI_ZOOM: std::cell::Cell<u8> = const { std::cell::Cell::new(app_core::settings::DEFAULT_UI_ZOOM) };
    static EFFECTIVE_FONT_SIZE: std::cell::Cell<u8> = const { std::cell::Cell::new(app_core::settings::DEFAULT_FONT_SIZE) };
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
    // A re-resolved family can refer to a newly available font even when its name is unchanged.
    clear_text_measurements();
}

#[cfg(any(windows, test))]
pub fn apply_font_size(size: u8) {
    if EFFECTIVE_FONT_SIZE.with(|current| current.replace(size) != size) {
        clear_text_measurements();
    }
}

#[cfg(any(windows, test))]
pub fn apply_ui_zoom(zoom: u8) {
    if EFFECTIVE_UI_ZOOM.with(|current| current.replace(zoom) != zoom) {
        clear_text_measurements();
    }
}

#[cfg(any(windows, test))]
pub fn apply_corner_radius(radius: u8) {
    EFFECTIVE_CORNER_RADIUS.with(|current| current.set(radius));
}

#[cfg(any(windows, test))]
pub fn apply_density(density: app_core::settings::InterfaceDensity) {
    EFFECTIVE_DENSITY.with(|current| current.set(density));
}

#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DensityMetrics {
    pub row_gap: f32,
    pub detail_gap: f32,
    pub track_padding: f32,
    pub extra_row_padding: f32,
    pub queue_gap: f32,
}

#[cfg(any(windows, test))]
impl DensityMetrics {
    pub const fn for_density(density: app_core::settings::InterfaceDensity) -> Self {
        use app_core::settings::InterfaceDensity::*;
        match density {
            Compact => Self {
                row_gap: METRICS.tight,
                detail_gap: 2.,
                track_padding: METRICS.tight,
                extra_row_padding: 0.,
                queue_gap: METRICS.compact,
            },
            Standard => Self {
                row_gap: METRICS.compact,
                detail_gap: METRICS.tight,
                track_padding: METRICS.compact,
                extra_row_padding: 0.,
                queue_gap: METRICS.related,
            },
            Comfortable => Self {
                row_gap: METRICS.related,
                detail_gap: 6.,
                track_padding: METRICS.related,
                extra_row_padding: 3.,
                queue_gap: METRICS.focal,
            },
        }
    }
}

#[cfg(any(windows, test))]
pub fn density_metrics() -> DensityMetrics {
    EFFECTIVE_DENSITY.with(|density| DensityMetrics::for_density(density.get()))
}

#[cfg(any(windows, test))]
fn scaled_corner_radius(radius: u8) -> f32 {
    f32::from(radius) * zoom_scale()
}

#[cfg(windows)]
pub fn preview_radius_px(radius: u8) -> gpui::Pixels {
    gpui::px(scaled_corner_radius(radius))
}

/// GPUI clamps the final painted corners to half the smaller element dimension.
#[cfg(any(windows, test))]
fn effective_corner_radius() -> f32 {
    EFFECTIVE_CORNER_RADIUS.with(|radius| scaled_corner_radius(radius.get()))
}

#[cfg(windows)]
pub fn radius_px() -> gpui::Pixels {
    gpui::px(effective_corner_radius())
}

/// Concentric corners for an inset highlight. GPUI caps both radii at the
/// painted bounds; subtracting the inset preserves that relationship even
/// when a large configured radius turns the outer control into a capsule.
#[cfg(any(windows, test))]
fn inset_radius(inset: f32) -> f32 {
    (effective_corner_radius() - inset * zoom_scale()).max(0.)
}

#[cfg(windows)]
pub fn inset_radius_px(inset: f32) -> gpui::Pixels {
    gpui::px(inset_radius(inset))
}

/// Checkboxes use a proportional inner mark. Both fixed-size shapes are bounded;
/// radio buttons remain circles.
#[cfg(any(windows, test))]
fn checkbox_radius(size: f32) -> f32 {
    (effective_corner_radius() * (size / 16.)).min(size * zoom_scale() / 2.)
}

#[cfg(windows)]
pub(crate) fn checkbox_radius_px(size: f32) -> gpui::Pixels {
    gpui::px(checkbox_radius(size))
}

/// App content scale only. Window coordinates and native DPI remain platform-owned.
pub fn zoom_scale() -> f32 {
    #[cfg(any(windows, test))]
    {
        EFFECTIVE_UI_ZOOM.with(|zoom| f32::from(zoom.get()) / 100.)
    }
    #[cfg(not(any(windows, test)))]
    {
        1.
    }
}

/// Convert baseline design geometry to effective logical pixels exactly once.
#[cfg(windows)]
pub fn ui_px(value: f32) -> gpui::Pixels {
    gpui::px(value * zoom_scale())
}

fn font_scale() -> f32 {
    #[cfg(any(windows, test))]
    {
        EFFECTIVE_FONT_SIZE
            .with(|size| f32::from(size.get()) / f32::from(app_core::settings::DEFAULT_FONT_SIZE))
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
pub fn apply_typeface(requested: &str, text: &gpui::TextSystem) {
    let effective = resolve_typeface(requested, |family, weight| {
        // GPUI's Windows backend uses DirectWrite's first matching face. Its public
        // font ID API detects absent families but does not expose actual face
        // weight or simulation flags. Verify those with the same native matcher.
        exact_windows_face(family, weight) && gpui_resolves_face(text, family, weight)
    });
    set_effective_typeface(effective);
}

#[cfg(windows)]
pub(crate) fn gpui_resolves_face(text: &gpui::TextSystem, family: &str, weight: u16) -> bool {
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
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextRole {
    Wordmark,
    PageTitle,
    SectionHeading,
    Body,
    Control,
    Status,
    Secondary,
}

// Scalar measurements of stable control labels are used repeatedly during layout.
// GPUI owns the actual shaped lines and glyph cache. Bound the extra cache so
// labels derived from filenames or timestamps cannot grow it indefinitely.
#[cfg(any(windows, test))]
#[derive(Default)]
struct TextMeasurements {
    widths: std::collections::HashMap<TextRole, std::collections::HashMap<String, f32>>,
    offsets: std::collections::HashMap<TextRole, f32>,
}

#[cfg(any(windows, test))]
thread_local! {
    static TEXT_MEASUREMENTS: std::cell::RefCell<TextMeasurements> =
        std::cell::RefCell::new(TextMeasurements::default());
}

#[cfg(any(windows, test))]
fn clear_text_measurements() {
    TEXT_MEASUREMENTS.with(|cache| *cache.borrow_mut() = TextMeasurements::default());
}

#[cfg(any(windows, test))]
pub(crate) fn cached_text_width(role: TextRole, label: &str, measure: impl FnOnce() -> f32) -> f32 {
    TEXT_MEASUREMENTS.with(|cache| {
        let mut cache = cache.borrow_mut();
        let widths = cache.widths.entry(role).or_default();
        if let Some(width) = widths.get(label) {
            return *width;
        }
        let width = measure();
        // Long dynamic labels are cheap to let GPUI handle without retaining them.
        if label.len() <= 128 {
            if widths.len() >= 128 {
                widths.clear();
            }
            widths.insert(label.to_owned(), width);
        }
        width
    })
}

#[cfg(any(windows, test))]
pub(crate) fn cached_text_offset(role: TextRole, measure: impl FnOnce() -> f32) -> f32 {
    TEXT_MEASUREMENTS.with(|cache| {
        *cache
            .borrow_mut()
            .offsets
            .entry(role)
            .or_insert_with(measure)
    })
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
            size: size * scale * zoom_scale(),
            line_height: line_height * scale * zoom_scale(),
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
        font_for_family(&self.family, self.weight, self.tabular_numbers)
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
    static FALLBACKS: std::sync::LazyLock<gpui::FontFallbacks> = std::sync::LazyLock::new(|| {
        gpui::FontFallbacks::from_fonts(vec!["Segoe UI".into(), "Segoe UI Symbol".into()])
    });
    font.fallbacks = Some(FALLBACKS.clone());
    font
}

pub const SPINNER_CYCLE_MS: u64 = 900;

/// Baseline logical geometry at 100% zoom; `ui_px` resolves it for content.
/// GPUI handles display scaling. Font size changes typography only.
#[derive(Clone, Copy, Debug)]
pub struct Metrics {
    pub inset: f32,
    pub page_vertical_inset: f32,
    pub content_max_width: f32,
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
    page_vertical_inset: 16.,
    content_max_width: 960.,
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

#[cfg(any(windows, test))]
pub fn apply_content_width_constraint(enabled: bool) {
    CONSTRAIN_CONTENT_WIDTH.with(|current| current.set(enabled));
}

/// Optional usable-width cap in scaled logical pixels. Both shell layout and
/// responsive measurements resolve the same preference.
#[cfg(any(windows, test))]
pub fn page_content_limit() -> Option<f32> {
    CONSTRAIN_CONTENT_WIDTH.with(|enabled| {
        enabled
            .get()
            .then(|| METRICS.content_max_width * zoom_scale())
    })
}

/// Usable page width, excluding the unscaled root border and scaled page insets.
#[cfg(any(windows, test))]
pub fn page_content_width(viewport_width: f32) -> f32 {
    let available =
        (viewport_width - 2. * METRICS.rule - 2. * METRICS.inset * zoom_scale()).max(0.);
    page_content_limit().map_or(available, |limit| available.min(limit))
}

pub const SURFACE_MOTION_MS: u64 = 300;
pub const DETAIL_MOTION_MS: u64 = 180;
pub const HOVER_MOTION_MS: u64 = 85;

/// Decorative durations only; never use these for work, input or feedback timing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MotionPolicy {
    pub surface_ms: u64,
    pub detail_ms: u64,
    pub hover_ms: u64,
    pub tooltip_ms: u64,
    pub spinner_ms: u64,
}

impl MotionPolicy {
    pub const fn resolve(speed: u8, reduced_motion: bool) -> Self {
        Self {
            surface_ms: motion_ms(SURFACE_MOTION_MS, 600, speed, reduced_motion),
            detail_ms: motion_ms(DETAIL_MOTION_MS, 360, speed, reduced_motion),
            hover_ms: motion_ms(HOVER_MOTION_MS, 300, speed, reduced_motion),
            tooltip_ms: motion_ms(125, 250, speed, reduced_motion),
            spinner_ms: motion_ms(SPINNER_CYCLE_MS, 2700, speed, reduced_motion),
        }
    }
}

const fn motion_ms(baseline: u64, maximum: u64, speed: u8, reduced_motion: bool) -> u64 {
    if speed == 0 || reduced_motion {
        return 0;
    }
    let duration = (baseline * 100).div_ceil(speed as u64);
    if duration > maximum {
        maximum
    } else {
        duration
    }
}

#[cfg(any(windows, test))]
pub fn apply_motion(speed: u8, reduced_motion: bool) {
    EFFECTIVE_MOTION.with(|current| current.set(MotionPolicy::resolve(speed, reduced_motion)));
}

#[cfg(any(windows, test))]
pub fn effective_motion() -> MotionPolicy {
    EFFECTIVE_MOTION.with(std::cell::Cell::get)
}

/// Surface changes own their entrance clock independently of element IDs and
/// render frequency. An optional visible starting opacity also enables a
/// first-surface entrance. Policy changes settle an in-flight fade.
#[cfg(any(windows, test))]
pub struct SurfaceEntrance<K> {
    key: Option<K>,
    started: Option<std::time::Instant>,
    duration_ms: u64,
}

#[cfg(any(windows, test))]
impl<K> Default for SurfaceEntrance<K> {
    fn default() -> Self {
        Self {
            key: None,
            started: None,
            duration_ms: 0,
        }
    }
}

#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EntranceFrame {
    pub opacity: f32,
    pub running: bool,
}

#[cfg(any(windows, test))]
impl<K: PartialEq> SurfaceEntrance<K> {
    pub fn sample(
        &mut self,
        key: K,
        now: std::time::Instant,
        duration_ms: u64,
        initial_opacity: Option<f32>,
    ) -> EntranceFrame {
        if self.key.as_ref() != Some(&key) {
            let transitioning = self.key.is_some() || initial_opacity.is_some();
            self.key = Some(key);
            self.started = (transitioning && duration_ms != 0).then_some(now);
        } else if self.duration_ms != duration_ms {
            self.started = None;
        }
        self.duration_ms = duration_ms;
        let opacity = self.started.map_or(1., |started| {
            let progress = (now.saturating_duration_since(started).as_secs_f32()
                / (duration_ms.max(1) as f32 / 1000.))
                .clamp(0., 1.);
            // Quadratic ease-out retains a perceptible fade through the middle
            // of the transition instead of converging almost immediately.
            let from = initial_opacity.unwrap_or(0.12);
            from + (1. - from) * (1. - (1. - progress).powi(2))
        });
        if opacity >= 1. {
            self.started = None;
        }
        EntranceFrame {
            opacity,
            running: self.started.is_some(),
        }
    }

    pub fn settle(&mut self) {
        self.started = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_measurements_reuse_results_and_invalidate_when_typography_changes() {
        clear_text_measurements();
        let role = TextRole::Control;
        let original_font = EFFECTIVE_FONT_SIZE.with(std::cell::Cell::get);
        let original_zoom = EFFECTIVE_UI_ZOOM.with(std::cell::Cell::get);
        let original_family = effective_typeface();

        assert_eq!(cached_text_width(role, "Appearance", || 80.), 80.);
        assert_eq!(cached_text_offset(role, || 2.), 2.);
        for _ in 0..100 {
            assert_eq!(
                cached_text_width(role, "Appearance", || panic!("repeated measurement")),
                80.
            );
            assert_eq!(
                cached_text_offset(role, || panic!("repeated measurement")),
                2.
            );
        }
        assert_eq!(cached_text_width(TextRole::Body, "Appearance", || 81.), 81.);
        assert_eq!(cached_text_width(role, "Theme", || 40.), 40.);

        apply_font_size(original_font + 1);
        assert_eq!(cached_text_width(role, "Appearance", || 90.), 90.);
        assert_eq!(cached_text_offset(role, || 3.), 3.);
        apply_ui_zoom(if original_zoom == 100 { 105 } else { 100 });
        assert_eq!(cached_text_width(role, "Appearance", || 95.), 95.);
        set_effective_typeface("Other family");
        assert_eq!(cached_text_width(role, "Appearance", || 100.), 100.);
        // Re-resolving a previously installed family must also invalidate the cache.
        set_effective_typeface("Other family");
        assert_eq!(cached_text_width(role, "Appearance", || 101.), 101.);

        set_effective_typeface(&original_family);
        apply_font_size(original_font);
        apply_ui_zoom(original_zoom);
    }

    #[test]
    fn text_measurements_bound_dynamic_labels() {
        clear_text_measurements();
        let role = TextRole::Control;
        for index in 0..300 {
            let label = format!("{index}.mp4");
            assert_eq!(
                cached_text_width(role, &label, || index as f32),
                index as f32
            );
        }
        TEXT_MEASUREMENTS.with(|cache| {
            assert!(cache.borrow().widths[&role].len() <= 128);
        });
        let long = "a".repeat(129);
        assert_eq!(cached_text_width(role, &long, || 1.), 1.);
        assert_eq!(cached_text_width(role, &long, || 2.), 2.);
        clear_text_measurements();
    }

    #[test]
    fn initial_surface_without_entrance_is_immediately_visible() {
        use std::time::{Duration, Instant};
        let mut entry = SurfaceEntrance::default();
        let start = Instant::now();
        let first = entry.sample("queue", start, 300, None);
        assert!(!first.running && first.opacity == 1.);
        assert_eq!(
            entry.sample("queue", start + Duration::from_millis(10), 300, None),
            first
        );
    }

    #[test]
    fn subtle_home_entrance_runs_on_start_and_return_without_replaying() {
        use std::time::{Duration, Instant};
        let mut entry = SurfaceEntrance::default();
        let start = Instant::now();
        let reduced = SurfaceEntrance::default().sample("home", start, 0, Some(0.6));
        assert!(!reduced.running && reduced.opacity == 1.);
        let first = entry.sample("home", start, 300, Some(0.6));
        assert!(first.running && first.opacity >= 0.6 && first.opacity < 1.);
        let middle = entry.sample("home", start + Duration::from_millis(150), 300, Some(0.6));
        assert!(middle.running && middle.opacity > first.opacity && middle.opacity < 1.);
        let done = entry.sample("home", start + Duration::from_millis(300), 300, Some(0.6));
        assert!(!done.running && done.opacity == 1.);
        assert_eq!(
            entry.sample("home", start + Duration::from_secs(1), 300, Some(0.6)),
            done
        );
        entry.sample("queue", start + Duration::from_secs(2), 300, None);
        assert_eq!(
            entry.sample("home", start + Duration::from_secs(3), 300, Some(0.6)),
            first
        );
        assert_eq!(
            entry.sample("home", start + Duration::from_secs(3), 0, Some(0.6)),
            done
        );
    }

    #[test]
    fn surface_entrance_runs_once_per_visible_surface_and_settles() {
        use std::time::{Duration, Instant};
        let mut entry = SurfaceEntrance::default();
        let start = Instant::now();
        entry.sample("landing", start, 300, None);
        let tab = entry.sample("remux", start, 300, None);
        assert!(tab.running && tab.opacity < 0.2);
        let middle = entry.sample("remux", start + Duration::from_millis(150), 300, None);
        assert!(middle.running && middle.opacity > 0.6 && middle.opacity < 0.9);
        let done = entry.sample("remux", start + Duration::from_millis(300), 300, None);
        assert!(!done.running && done.opacity == 1.);
        assert_eq!(
            entry.sample("remux", start + Duration::from_secs(2), 300, None),
            done
        );
        let next = entry.sample("audio", start + Duration::from_secs(2), 300, None);
        assert!(next.running && next.opacity == tab.opacity);
        entry.settle();
        assert!(
            !entry
                .sample("audio", start + Duration::from_millis(2051), 300, None)
                .running
        );
    }

    #[test]
    fn surface_entrance_respects_motion_changes_without_replaying() {
        let mut entry = SurfaceEntrance::default();
        let now = std::time::Instant::now();
        assert!(!entry.sample(1, now, 0, None).running);
        assert!(!entry.sample(1, now, 300, None).running);
        assert!(entry.sample(2, now, 300, None).running);
        assert!(!entry.sample(2, now, 150, None).running);
        assert!(entry.sample(3, now, 150, None).running);
        let reduced = entry.sample(3, now, 0, None);
        assert!(!reduced.running && reduced.opacity == 1.);
        assert!(!entry.sample(3, now, 300, None).running);
    }

    #[test]
    fn motion_policy_scales_duration_inversely_and_bounds_slow_motion() {
        let default = MotionPolicy::resolve(100, false);
        assert_eq!(
            (
                default.surface_ms,
                default.detail_ms,
                default.hover_ms,
                default.tooltip_ms,
                default.spinner_ms
            ),
            (300, 180, 85, 125, 900)
        );
        let fast = MotionPolicy::resolve(200, false);
        assert_eq!(
            (
                fast.surface_ms,
                fast.detail_ms,
                fast.hover_ms,
                fast.tooltip_ms,
                fast.spinner_ms
            ),
            (150, 90, 43, 63, 450)
        );
        let slow = MotionPolicy::resolve(50, false);
        assert_eq!(
            (
                slow.surface_ms,
                slow.detail_ms,
                slow.hover_ms,
                slow.tooltip_ms,
                slow.spinner_ms
            ),
            (600, 360, 170, 250, 1800)
        );
        let capped = MotionPolicy::resolve(1, false);
        assert_eq!(
            (
                capped.surface_ms,
                capped.detail_ms,
                capped.hover_ms,
                capped.tooltip_ms,
                capped.spinner_ms
            ),
            (600, 360, 300, 250, 2700)
        );
    }

    #[test]
    fn motion_policy_settles_when_disabled_and_restores_current_preference() {
        apply_motion(0, false);
        let disabled = effective_motion();
        assert_eq!(
            (
                disabled.surface_ms,
                disabled.detail_ms,
                disabled.hover_ms,
                disabled.tooltip_ms,
                disabled.spinner_ms
            ),
            (0, 0, 0, 0, 0)
        );
        apply_motion(200, true);
        assert_eq!(effective_motion(), disabled);
        apply_motion(50, true);
        assert_eq!(effective_motion(), disabled);
        apply_motion(50, false);
        assert_eq!(effective_motion().spinner_ms, 1800);
        apply_motion(100, false);
        assert_eq!(effective_motion().spinner_ms, 900);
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

    #[test]
    fn nested_highlights_use_concentric_scaled_corners() {
        for zoom in [80, 100, 150] {
            apply_ui_zoom(zoom);
            for radius in [0, 2, 4, 12, 24] {
                apply_corner_radius(radius);
                let expected = (f32::from(radius) - 3.).max(0.) * zoom_scale();
                assert!((inset_radius(3.) - expected).abs() < 0.001);
            }
        }
        apply_ui_zoom(100);
        apply_corner_radius(app_core::settings::DEFAULT_CORNER_RADIUS);
    }

    #[test]
    fn corner_radius_scales_independently_of_typography() {
        for zoom in [80, 100, 150] {
            apply_ui_zoom(zoom);
            for radius in 0..=app_core::settings::MAX_CORNER_RADIUS {
                apply_corner_radius(radius);
                assert_eq!(scaled_corner_radius(radius), effective_corner_radius());
            }
        }
        apply_corner_radius(app_core::settings::DEFAULT_CORNER_RADIUS);
        apply_ui_zoom(app_core::settings::DEFAULT_UI_ZOOM);
    }

    #[test]
    fn density_preserves_standard_spacing_and_does_not_scale_typography() {
        use app_core::settings::InterfaceDensity::*;
        let standard = DensityMetrics::for_density(Standard);
        assert_eq!(standard.row_gap, METRICS.compact);
        assert_eq!(standard.detail_gap, METRICS.tight);
        assert_eq!(standard.track_padding, METRICS.compact);
        assert_eq!(standard.queue_gap, METRICS.related);
        assert_eq!(standard.extra_row_padding, 0.);
        for zoom in [80, 100, 150] {
            apply_ui_zoom(zoom);
            let text = TextRole::Body.resolve();
            let compact = DensityMetrics::for_density(Compact);
            let comfortable = DensityMetrics::for_density(Comfortable);
            assert!(compact.row_gap < standard.row_gap && standard.row_gap < comfortable.row_gap);
            assert!(
                compact.track_padding < standard.track_padding
                    && standard.track_padding < comfortable.track_padding
            );
            assert!(
                compact.queue_gap < standard.queue_gap
                    && standard.queue_gap < comfortable.queue_gap
            );
            for density in [Compact, Standard, Comfortable] {
                apply_density(density);
                assert_eq!(density_metrics(), DensityMetrics::for_density(density));
                assert_eq!(TextRole::Body.resolve(), text);
                assert_eq!(zoom_scale(), f32::from(zoom) / 100.);
            }
        }
        apply_density(Standard);
        apply_ui_zoom(app_core::settings::DEFAULT_UI_ZOOM);
    }

    #[test]
    fn rounding_scales_once_and_clamps_small_markers_without_affecting_typography() {
        for zoom in [80, 100, 150] {
            apply_ui_zoom(zoom);
            let factor = f32::from(zoom) / 100.;
            let text = TextRole::Control.resolve();
            for radius in [0, 4, 12] {
                apply_corner_radius(radius);
                assert!((effective_corner_radius() - f32::from(radius) * factor).abs() < 0.001);
                assert!((checkbox_radius(16.) - f32::from(radius).min(8.) * factor).abs() < 0.001);
                assert!(
                    (checkbox_radius(8.) - (f32::from(radius) / 2.).min(4.) * factor).abs() < 0.001
                );
                assert_eq!(TextRole::Control.resolve(), text);
            }
        }
        apply_corner_radius(app_core::settings::DEFAULT_CORNER_RADIUS);
        apply_ui_zoom(100);
    }

    #[test]
    fn zoom_scales_geometry_and_composes_with_font_size_once() {
        for zoom in [80, 100, 150] {
            apply_ui_zoom(zoom);
            let factor = f32::from(zoom) / 100.;
            assert_eq!(zoom_scale(), factor);
            for font_size in [6, 14, 20, 72] {
                apply_font_size(font_size);
                let body = TextRole::Body.resolve();
                let brand = TextRole::Wordmark.resolve();
                assert!((body.size - f32::from(font_size) * factor).abs() < 0.001);
                assert!(
                    (body.line_height - 20. * f32::from(font_size) / 14. * factor).abs() < 0.001
                );
                assert_eq!(brand.size, 26. * factor);
                assert_eq!(brand.line_height, 32. * factor);
            }
        }
        apply_ui_zoom(100);
        apply_font_size(14);
    }

    #[test]
    fn page_width_respects_viewport_and_zoom() {
        for zoom in [80, 100, 150] {
            apply_ui_zoom(zoom);
            let scale = zoom_scale();
            let padding = 2. * METRICS.inset * scale + 2. * METRICS.rule;
            let cap = 960. * scale;
            for enabled in [false, true, false] {
                apply_content_width_constraint(enabled);
                assert_eq!(page_content_limit(), enabled.then_some(cap));
                for (viewport, expected) in [
                    (0., 0.),
                    (padding, 0.),
                    (padding + 320. * scale, 320. * scale),
                    (padding + cap, cap),
                    (3840., if enabled { cap } else { 3840. - padding }),
                ] {
                    assert!((page_content_width(viewport) - expected).abs() < 0.001);
                }
            }
        }
        apply_ui_zoom(100);
    }

    #[test]
    fn window_contrast_preserves_opaque_content_and_backing() {
        use app_core::settings::{BackgroundMode, ContrastLevel, WindowBackground};
        for base in [Palette::DARK, Palette::LIGHT] {
            assert_eq!(
                base.for_window(
                    WindowBackground {
                        opacity: 100,
                        mode: BackgroundMode::Opaque
                    },
                    ContrastLevel::default()
                ),
                base
            );
            for opacity in
                app_core::settings::MIN_WINDOW_OPACITY..=app_core::settings::MAX_WINDOW_OPACITY
            {
                let background = WindowBackground {
                    opacity,
                    mode: BackgroundMode::Blurred,
                };
                let mut previous_alpha = 0;
                for level in [0, 50, 100] {
                    let palette = base.for_window(background, ContrastLevel::new(level));
                    let alpha = palette.control & 255;
                    assert!(
                        alpha >= previous_alpha,
                        "control alpha decreased at {opacity}% opacity and {level}% contrast: {previous_alpha} -> {alpha}"
                    );
                    previous_alpha = alpha;
                    assert_eq!(
                        palette.workspace_background(opacity),
                        base.workspace_background(opacity)
                    );
                    assert_eq!(palette.popover, base.popover);
                    assert_eq!(palette.primary, base.primary);
                    assert_eq!(palette.primary_foreground, base.primary_foreground);
                    assert_ne!(palette.control_hover(), palette.control_pressed());
                    for desktop in [0x000000ff, 0xffffffff] {
                        let backing = composite(palette.workspace_background(opacity), desktop);
                        for fill in [
                            palette.control,
                            palette.control_hover(),
                            palette.control_pressed(),
                        ] {
                            let surface = composite(fill, backing);
                            for ink in [palette.foreground, palette.secondary()] {
                                assert!(
                                    contrast(ink, surface) >= ContrastLevel::new(level).target(),
                                    "{level}% contrast at {opacity}% opacity: {ink:08x} on {surface:08x}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn section_separators_are_muted_and_preserve_increased_contrast() {
        use app_core::settings::ContrastLevel;
        for base in [Palette::DARK, Palette::LIGHT] {
            let mut previous_alpha = 0;
            for level in 0..=100 {
                let palette = base.with_contrast(ContrastLevel::new(level));
                let separator = palette.separator();
                let section = palette.section_separator();
                assert_eq!(section & !255, separator & !255);
                assert!((section & 255) >= previous_alpha);
                assert!((section & 255) <= (separator & 255));
                if level == 0 {
                    assert!((section & 255) < (separator & 255));
                } else if level == 100 {
                    assert_eq!(section, separator);
                }
                previous_alpha = section & 255;
            }
        }
    }

    #[test]
    fn contrast_increases_readability_without_changing_theme_surfaces() {
        use app_core::settings::{BackgroundMode, ContrastLevel, WindowBackground};
        let window = WindowBackground {
            opacity: 100,
            mode: BackgroundMode::Opaque,
        };
        for base in [Palette::DARK, Palette::LIGHT] {
            let mut previous = [0.; 10];
            for level in [0, 50, 100] {
                let palette = base.for_window(window, ContrastLevel::new(level));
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
                for (now, before) in ratios.into_iter().zip(previous) {
                    assert!(now >= before);
                }
                previous = ratios;
                assert_eq!(palette.control, base.control);
                if level == 100 {
                    for ink in [
                        palette.foreground,
                        palette.secondary(),
                        palette.status_positive,
                        palette.status_negative,
                        palette.status_pending,
                    ] {
                        assert!(contrast(ink, palette.background) >= 7.);
                    }
                    assert!(
                        contrast(palette.disabled(), palette.background)
                            < contrast(palette.secondary(), palette.background)
                    );
                    assert!(
                        contrast(palette.faint(), palette.background)
                            < contrast(palette.secondary(), palette.background)
                    );
                }
            }
        }
    }

    #[test]
    fn essential_labels_keep_normal_text_contrast_in_both_palettes() {
        for palette in [Palette::DARK, Palette::LIGHT] {
            for surface in [palette.background, palette.control, palette.popover] {
                for fill in [0, palette.hover(), palette.pressed(), palette.selection] {
                    let background = composite(fill, surface);
                    assert!(contrast(palette.foreground, background) >= 4.5);
                }
                assert!(contrast(palette.secondary(), surface) >= 4.5);
                for fill in [
                    palette.primary,
                    palette.primary_hover(),
                    palette.primary_pressed(),
                ] {
                    assert!(contrast(palette.primary_foreground, composite(fill, surface)) >= 4.5);
                }
            }
        }
    }

    #[test]
    fn persistent_choices_are_distinct_and_keep_readable_labels() {
        use app_core::settings::{BackgroundMode, ContrastLevel, WindowBackground};
        for base in [Palette::DARK, Palette::LIGHT] {
            for (mode, opacity) in [
                (BackgroundMode::Opaque, 100),
                (BackgroundMode::Blurred, 85),
                (BackgroundMode::Mica, 85),
            ] {
                for level in [0, 50, 100] {
                    let palette = base.for_window(
                        WindowBackground { mode, opacity },
                        ContrastLevel::new(level),
                    );
                    for quiet in [true, false] {
                        let pressed = if quiet {
                            palette.pressed()
                        } else {
                            palette.control_pressed()
                        };
                        let selected = palette.choice_fill(quiet);
                        let local = composite(palette.control, palette.background);
                        assert_ne!(
                            composite(selected, local),
                            composite(pressed, local),
                            "{mode:?}, {opacity}%, contrast {level}, quiet {quiet}, polarity {:?}",
                            base.polarity
                        );
                        assert!(contrast(palette.foreground, composite(selected, local)) >= 4.5);
                        if !quiet && (pressed & 255) == (palette.control & 255) {
                            assert_eq!(selected & 255, pressed & 255);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn scheduler_status_indicators_remain_distinguishable_on_both_palettes() {
        for palette in [Palette::DARK, Palette::LIGHT] {
            for color in [
                palette.status_positive,
                palette.status_negative,
                palette.status_pending,
                palette.faint(),
            ] {
                assert!(contrast(color, palette.background) >= 3.);
            }
        }
    }
}

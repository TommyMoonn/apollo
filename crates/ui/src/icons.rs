//! Semantic icon roles, immutable pack manifests and GPUI asset resolution.
//!
//! Feature views never select pack paths. The default artwork is Lucide 0.468.0.
use std::{cell::RefCell, sync::OnceLock};

use app_core::settings::IconPackPreference;

#[derive(Clone, Copy)]
struct IconAsset {
    roles: &'static [IconRole],
    path: &'static str,
    bytes: &'static [u8],
}

// Keep the inventory and default mapping together. Distinct meanings can share
// artwork in Lucide while remaining independently mappable in another pack.
macro_rules! lucide_icons {
    ($($file:literal => [$($role:ident),+]),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum IconRole { $($($role),+),+ }

        impl IconRole {
            const ALL: &'static [Self] = &[$($(Self::$role),+),+];
        }

        const LUCIDE_ASSETS: &[IconAsset] = &[
            $(IconAsset {
                roles: &[$(IconRole::$role),+],
                path: concat!("icons/", $file),
                bytes: include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/icons/", $file)),
            }),+
        ];
    };
}

lucide_icons! {
    "arrow-left.svg" => [Back],
    "settings.svg" => [Settings, Interface],
    "palette.svg" => [Appearance],
    "keyboard.svg" => [Shortcuts],
    "chevron-down.svg" => [Expand],
    "arrow-up.svg" => [MoveEarlier],
    "grip-vertical.svg" => [Grip],
    "arrow-down.svg" => [MoveLater],
    "pencil.svg" => [Edit],
    "trash.svg" => [Delete],
    "folder.svg" => [OpenFolder],
    "chevron-left.svg" => [Previous],
    "chevron-right.svg" => [Next],
    "chevrons-left.svg" => [JumpBackward],
    "chevrons-right.svg" => [JumpForward],
    "play.svg" => [Play],
    "pause.svg" => [Pause],
    "copy.svg" => [Copy],
    "minus.svg" => [Decrease, Cancelled],
    "plus.svg" => [Increase],
    "check.svg" => [Completed],
    "x.svg" => [Failed],
    "list.svg" => [Queue],
    "info.svg" => [Unavailable],
    "alert-circle.svg" => [Warning, Error],
    "operation-mix.svg" => [AudioMix],
    "operation-upscale.svg" => [VideoUpscale],
    "operation-remux.svg" => [Remux],
    "operation-extract.svg" => [AudioExtract],
    "operation-frame.svg" => [FrameCapture],
}

pub(crate) const SPINNER_PATH: &str = "icons/spinner.svg";
const FIXED_ASSETS: &[(&str, &[u8])] = &[
    (
        "apollo-logo.png",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../assets/apollo-logo.png"
        )),
    ),
    (
        SPINNER_PATH,
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../assets/icons/spinner.svg"
        )),
    ),
];

pub struct IconPack {
    pub id: IconPackPreference,
    #[cfg(windows)]
    pub label: &'static str,
    source: &'static str,
    revision: &'static str,
    notice: &'static str,
    assets: &'static [IconAsset],
    // A fallback is a specific role with a reviewable reason, never a blanket
    // missing-role policy. Lucide itself must cover every role directly.
    fallbacks: &'static [(IconRole, &'static str)],
}

static LUCIDE: IconPack = IconPack {
    id: IconPackPreference::Lucide,
    #[cfg(windows)]
    label: "Lucide",
    source: "https://github.com/lucide-icons/lucide",
    revision: "0.468.0",
    notice: "Lucide and Feather in THIRD_PARTY_NOTICES.md",
    assets: LUCIDE_ASSETS,
    fallbacks: &[],
};

// Each manifest embeds only the glyphs Apollo uses, never an entire icon library.
macro_rules! pack_assets {
    ($family:literal, $($file:literal => [$($role:ident),+]),+ $(,)?) => {
        &[$(IconAsset {
            roles: &[$(IconRole::$role),+],
            path: concat!("icons/", $family, "/", $file, ".svg"),
            bytes: include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/icons/", $family, "/", $file, ".svg")),
        }),+]
    };
}

// These Apollo-authored symbols have no pinned family-specific artwork.
// Keep the fallback explicit and restricted to shared navigation roles.
const SHARED_FALLBACKS: &[(IconRole, &str)] = &[
    (IconRole::Shortcuts, "Shared Apollo keyboard glyph"),
    (IconRole::Grip, "Shared six-dot reorder grip"),
    (IconRole::AudioMix, "Shared Apollo operation glyph"),
    (IconRole::VideoUpscale, "Shared Apollo operation glyph"),
    (IconRole::Remux, "Shared Apollo operation glyph"),
    (IconRole::AudioExtract, "Shared Apollo operation glyph"),
    (IconRole::FrameCapture, "Shared Apollo operation glyph"),
];

static TABLER: IconPack = IconPack {
    id: IconPackPreference::Tabler,
    #[cfg(windows)]
    label: "Tabler",
    source: "https://github.com/tabler/tabler-icons",
    revision: "3.55.0 (Iconify blob fb7157659832a2d8bf44c6629d7a56592786c248)",
    notice: "Tabler in THIRD_PARTY_NOTICES.md",
    assets: pack_assets!("tabler",
        "arrow-left" => [Back],
        "settings" => [Settings, Interface],
        "palette" => [Appearance],
        "chevron-down" => [Expand],
        "arrow-up" => [MoveEarlier],
        "arrow-down" => [MoveLater],
        "pencil" => [Edit],
        "trash" => [Delete],
        "folder-open" => [OpenFolder],
        "chevron-left" => [Previous],
        "chevron-right" => [Next],
        "chevrons-left" => [JumpBackward],
        "chevrons-right" => [JumpForward],
        "player-play" => [Play],
        "player-pause" => [Pause],
        "copy" => [Copy],
        "minus" => [Decrease, Cancelled],
        "plus" => [Increase],
        "check" => [Completed],
        "x" => [Failed],
        "list" => [Queue],
        "info-circle" => [Unavailable],
        "alert-circle" => [Warning, Error],
    ),
    fallbacks: SHARED_FALLBACKS,
};

static PHOSPHOR: IconPack = IconPack {
    id: IconPackPreference::Phosphor,
    #[cfg(windows)]
    label: "Phosphor",
    source: "https://github.com/phosphor-icons/core",
    revision: "2.1.1 (Iconify blob bcf0b7ebcc18a0a451e37fc884ca3166997ea690)",
    notice: "Phosphor in THIRD_PARTY_NOTICES.md",
    assets: pack_assets!("phosphor",
        "arrow-left" => [Back],
        "gear-six" => [Settings, Interface],
        "palette" => [Appearance],
        "caret-down" => [Expand],
        "arrow-up" => [MoveEarlier],
        "arrow-down" => [MoveLater],
        "pencil-simple" => [Edit],
        "trash" => [Delete],
        "folder-open" => [OpenFolder],
        "caret-left" => [Previous],
        "caret-right" => [Next],
        "caret-double-left" => [JumpBackward],
        "caret-double-right" => [JumpForward],
        "play" => [Play],
        "pause" => [Pause],
        "copy" => [Copy],
        "minus" => [Decrease, Cancelled],
        "plus" => [Increase],
        "check" => [Completed],
        "x" => [Failed],
        "list-bullets" => [Queue],
        "info" => [Unavailable],
        "warning-circle" => [Warning, Error],
    ),
    fallbacks: SHARED_FALLBACKS,
};

static ICONOIR: IconPack = IconPack {
    id: IconPackPreference::Iconoir,
    #[cfg(windows)]
    label: "Iconoir",
    source: "https://github.com/iconoir-icons/iconoir",
    revision: "7.12.2 (Iconify blob a30c7ba9b5f16d55bfbbf14eefd72aa6922bccb1)",
    notice: "Iconoir in THIRD_PARTY_NOTICES.md",
    assets: pack_assets!("iconoir",
        "arrow-left" => [Back],
        "settings" => [Settings, Interface],
        "palette" => [Appearance],
        "nav-arrow-down" => [Expand],
        "arrow-up" => [MoveEarlier],
        "arrow-down" => [MoveLater],
        "edit-pencil" => [Edit],
        "trash" => [Delete],
        "folder" => [OpenFolder],
        "nav-arrow-left" => [Previous],
        "nav-arrow-right" => [Next],
        "fast-arrow-left" => [JumpBackward],
        "fast-arrow-right" => [JumpForward],
        "play" => [Play],
        "pause" => [Pause],
        "copy" => [Copy],
        "minus" => [Decrease, Cancelled],
        "plus" => [Increase],
        "check" => [Completed],
        "xmark" => [Failed],
        "list" => [Queue],
        "info-circle" => [Unavailable],
        "warning-circle" => [Warning, Error],
    ),
    fallbacks: SHARED_FALLBACKS,
};

static REICON: IconPack = IconPack {
    id: IconPackPreference::Reicon,
    #[cfg(windows)]
    label: "Reicon",
    source: "https://github.com/dqev/reicon",
    revision: "v1.5.0 (data blob 3642a7851b1093d21421f6294b3d002fa341ce67)",
    notice: "Reicon in THIRD_PARTY_NOTICES.md",
    assets: pack_assets!("reicon",
        "arrow-left" => [Back],
        "setting" => [Settings, Interface],
        "paintbrush" => [Appearance],
        "chevron-down" => [Expand],
        "arrow-up" => [MoveEarlier],
        "arrow-down" => [MoveLater],
        "edit" => [Edit],
        "trash9" => [Delete],
        "folder4" => [OpenFolder],
        "chevron-left" => [Previous],
        "chevron-right" => [Next],
        "arrows-left" => [JumpBackward],
        "arrows-right" => [JumpForward],
        "play3" => [Play],
        "pause3" => [Pause],
        "copy3" => [Copy],
        "minus" => [Decrease, Cancelled],
        "plus" => [Increase],
        "check" => [Completed],
        "x" => [Failed],
        "list3" => [Queue],
        "info-circle" => [Unavailable],
        "alert-circle" => [Warning, Error],
    ),
    fallbacks: SHARED_FALLBACKS,
};

const PACKS: &[&IconPack] = &[&LUCIDE, &TABLER, &PHOSPHOR, &ICONOIR, &REICON];

impl IconPack {
    #[cfg(windows)]
    pub fn preview_path(&self, role: IconRole) -> &'static str {
        // Only validated packs are exposed to the picker.
        self.resolve(role)
            .expect("registered pack covers preview role")
            .path
    }

    fn asset(&self, role: IconRole) -> Option<IconAsset> {
        self.assets
            .iter()
            .find(|asset| asset.roles.contains(&role))
            .copied()
    }

    fn resolve(&self, role: IconRole) -> Option<IconAsset> {
        self.asset(role).or_else(|| {
            if self.fallbacks.iter().any(|(mapped, _)| *mapped == role) {
                LUCIDE.asset(role)
            } else {
                None
            }
        })
    }

    /// Structural registration gate. SVG rasterization and visual inspection are
    /// separate onboarding checks; do not parse or validate assets during rendering.
    fn validate(&self) -> Result<(), String> {
        if [self.source, self.revision, self.notice]
            .iter()
            .any(|value| value.trim().is_empty())
        {
            return Err("Missing upstream or license metadata".into());
        }
        if self.id == IconPackPreference::Lucide && !self.fallbacks.is_empty() {
            return Err("Lucide cannot depend on fallback icons".into());
        }
        for (index, asset) in self.assets.iter().enumerate() {
            if asset.roles.is_empty()
                || !asset.path.starts_with("icons/")
                || !asset.path.ends_with(".svg")
                || asset.path.contains('\\')
                || asset
                    .path
                    .split('/')
                    .any(|part| matches!(part, "" | "." | ".."))
                || FIXED_ASSETS.iter().any(|(path, _)| *path == asset.path)
                || self.assets[..index]
                    .iter()
                    .any(|other| other.path == asset.path)
                || !std::str::from_utf8(asset.bytes).is_ok_and(|svg| {
                    svg.trim_start().starts_with("<svg") && svg.trim_end().ends_with("</svg>")
                })
            {
                return Err(format!("Invalid or duplicate SVG asset: {}", asset.path));
            }
        }
        for &(role, reason) in self.fallbacks {
            if reason.trim().is_empty() || LUCIDE.asset(role).is_none() {
                return Err(format!("Invalid Lucide fallback: {role:?}"));
            }
        }
        for &role in IconRole::ALL {
            let direct = self
                .assets
                .iter()
                .flat_map(|asset| asset.roles)
                .filter(|&&mapped| mapped == role)
                .count();
            let fallback = self
                .fallbacks
                .iter()
                .filter(|(mapped, _)| *mapped == role)
                .count();
            if direct + fallback != 1 {
                return Err(format!("Expected exactly one mapping for {role:?}"));
            }
        }
        Ok(())
    }
}

type ResolvedPaths = [&'static str; IconRole::ALL.len()];

fn resolved_paths(pack: &IconPack) -> ResolvedPaths {
    std::array::from_fn(|index| {
        pack.resolve(IconRole::ALL[index])
            .expect("registered icon pack covers every role")
            .path
    })
}

thread_local! {
    // Apollo has one foreground UI window, like the effective typography and
    // geometry settings. Resolve the table only when the preference changes;
    // drawing an icon is a single indexed lookup without allocation.
    static ACTIVE_PATHS: RefCell<ResolvedPaths> = RefCell::new(resolved_paths(&LUCIDE));
}

// Validation is performed once per process, not during ordinary view rendering.
pub fn available_packs() -> &'static [&'static IconPack] {
    static VALIDATED: OnceLock<Vec<&'static IconPack>> = OnceLock::new();
    VALIDATED.get_or_init(|| {
        PACKS
            .iter()
            .copied()
            .filter(|pack| pack.validate().is_ok())
            .collect()
    })
}

fn resolve_pack(packs: &[&'static IconPack], preference: IconPackPreference) -> &'static IconPack {
    packs
        .iter()
        .copied()
        .find(|pack| pack.id == preference)
        .unwrap_or(&LUCIDE)
}

fn effective_pack(preference: IconPackPreference) -> &'static IconPack {
    resolve_pack(available_packs(), preference)
}

#[cfg(windows)]
pub fn effective_preference(preference: IconPackPreference) -> IconPackPreference {
    effective_pack(preference).id
}

pub fn apply_pack(preference: IconPackPreference) {
    ACTIVE_PATHS.with(|paths| *paths.borrow_mut() = resolved_paths(effective_pack(preference)));
}

impl IconRole {
    pub fn path(self) -> &'static str {
        ACTIVE_PATHS.with(|paths| paths.borrow()[self as usize])
    }
}

fn embedded_assets() -> impl Iterator<Item = (&'static str, &'static [u8])> {
    FIXED_ASSETS.iter().copied().chain(
        PACKS
            .iter()
            .flat_map(|pack| pack.assets.iter().map(|asset| (asset.path, asset.bytes))),
    )
}

fn asset_bytes(path: &str) -> Option<&'static [u8]> {
    embedded_assets()
        .find(|(name, _)| *name == path)
        .map(|(_, bytes)| bytes)
}

#[cfg(windows)]
pub struct Assets;

#[cfg(windows)]
impl gpui::AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        Ok(asset_bytes(path).map(std::borrow::Cow::Borrowed))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<gpui::SharedString>> {
        Ok(embedded_assets()
            .filter(|(name, _)| name.starts_with(path))
            .map(|(name, _)| name.into())
            .collect())
    }
}

/// Register the two bundled families on the application's text system at startup.
#[cfg(windows)]
pub fn register_fonts(fonts: &gpui::TextSystem) -> Result<(), String> {
    use crate::design::{FONT_FAMILY, WORDMARK_FAMILY};
    use std::borrow::Cow;
    fonts
        .add_fonts(vec![
            Cow::Borrowed(
                include_bytes!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../assets/fonts/Geist-Variable.ttf"
                ))
                .as_slice(),
            ),
            Cow::Borrowed(
                include_bytes!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../assets/fonts/FiraCode-Regular.ttf"
                ))
                .as_slice(),
            ),
        ])
        .map_err(|error| format!("Could not register Apollo's fonts: {error:#}"))?;
    for (family, weight) in [
        (FONT_FAMILY, 400),
        (FONT_FAMILY, 500),
        (FONT_FAMILY, 600),
        (WORDMARK_FAMILY, 400),
    ] {
        if !crate::design::gpui_resolves_face(fonts, family, weight) {
            return Err(format!(
                "The bundled {family} font weight {weight} could not be resolved."
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn registered_packs_cover_roles_and_have_unique_embedded_paths() {
        for (index, pack) in PACKS.iter().enumerate() {
            assert!(!PACKS[..index].iter().any(|other| other.id == pack.id));
            pack.validate().unwrap();
            for &role in IconRole::ALL {
                let asset = pack.resolve(role).unwrap();
                assert_eq!(asset_bytes(asset.path), Some(asset.bytes));
            }
        }
        let mut paths = BTreeSet::new();
        for (path, bytes) in embedded_assets() {
            assert!(paths.insert(path), "Duplicate path: {path}");
            assert!(!bytes.is_empty(), "Empty asset: {path}");
        }
        assert!(asset_bytes("icons/missing.svg").is_none());
        assert!(asset_bytes(SPINNER_PATH).is_some());
    }

    #[test]
    fn selecting_each_pack_resolves_its_own_artwork_and_preserves_fixed_assets() {
        let preferences = [
            IconPackPreference::Lucide,
            IconPackPreference::Tabler,
            IconPackPreference::Phosphor,
            IconPackPreference::Iconoir,
            IconPackPreference::Reicon,
        ];
        assert_eq!(available_packs().len(), preferences.len());
        for preference in preferences {
            let pack = effective_pack(preference);
            assert_eq!(pack.id, preference);
            apply_pack(preference);
            for &role in IconRole::ALL {
                let asset = pack.resolve(role).expect("all shipped roles resolve");
                assert_eq!(role.path(), asset.path);
                if preference != IconPackPreference::Lucide && pack.asset(role).is_some() {
                    assert_ne!(role.path(), LUCIDE.asset(role).unwrap().path);
                } else if preference != IconPackPreference::Lucide {
                    assert!(SHARED_FALLBACKS.iter().any(|(mapped, _)| *mapped == role));
                    assert_eq!(role.path(), LUCIDE.asset(role).unwrap().path);
                }
            }
            assert_eq!(asset_bytes(SPINNER_PATH), Some(FIXED_ASSETS[1].1));
        }
        apply_pack(IconPackPreference::Lucide);
        assert_eq!(IconRole::Edit.path(), "icons/pencil.svg");
    }

    #[test]
    fn unavailable_pack_resolves_to_lucide() {
        let pack = resolve_pack(&[&LUCIDE], IconPackPreference::Reicon);
        assert_eq!(pack.id, IconPackPreference::Lucide);
        assert_eq!(resolved_paths(pack), resolved_paths(&LUCIDE));
    }

    #[test]
    fn validation_rejects_missing_ambiguous_and_undocumented_mappings() {
        let mut pack = IconPack {
            id: IconPackPreference::Tabler,
            ..LUCIDE
        };
        pack.assets = &LUCIDE_ASSETS[1..];
        assert!(pack.validate().is_err());
        pack.fallbacks = &[(IconRole::Back, "Reviewed isolated fallback")];
        pack.validate().unwrap();
        assert_eq!(
            pack.resolve(IconRole::Back).unwrap().path,
            "icons/arrow-left.svg"
        );
        pack.fallbacks = &[(IconRole::Back, "")];
        assert!(pack.validate().is_err());
        pack.assets = LUCIDE_ASSETS;
        pack.fallbacks = &[(IconRole::Back, "Duplicate")];
        assert!(pack.validate().is_err());
        pack.fallbacks = &[];
        const BAD: &[IconAsset] = &[IconAsset {
            roles: &[IconRole::Back],
            path: SPINNER_PATH,
            bytes: b"<svg></svg>",
        }];
        pack.assets = BAD;
        assert!(pack.validate().is_err());
    }

    #[cfg(windows)]
    #[test]
    fn embedded_svgs_rasterize_with_pinned_gpui() {
        use gpui::{AssetSource, SvgRenderer};
        let renderer = SvgRenderer::new(std::sync::Arc::new(Assets));
        for path in Assets.list("icons/").unwrap() {
            let bytes = Assets.load(path.as_ref()).unwrap().unwrap();
            let image = renderer
                .render_single_frame(&bytes, 1.0)
                .unwrap_or_else(|error| panic!("{path}: {error}"));
            assert!(
                image
                    .as_bytes(0)
                    .unwrap()
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|pixel| pixel[3] > 0),
                "Invisible icon: {path}"
            );
        }
    }
}

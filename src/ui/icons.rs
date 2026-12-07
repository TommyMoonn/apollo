//! Semantic icon roles, immutable pack manifests and GPUI asset resolution.
//!
//! The current artwork is Lucide 0.468.0. Feature views never select pack paths.
use std::cell::RefCell;

use crate::settings::IconPackPreference;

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
                bytes: include_bytes!(concat!("../../assets/icons/", $file)),
            }),+
        ];
    };
}

lucide_icons! {
    "arrow-left.svg" => [Back],
    "settings.svg" => [Settings],
    "palette.svg" => [Appearance],
    "chevron-down.svg" => [Expand],
    "arrow-up.svg" => [MoveEarlier],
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
}

pub(super) const SPINNER_PATH: &str = "icons/spinner.svg";
const FIXED_ASSETS: &[(&str, &[u8])] = &[
    (
        "apollo-logo.png",
        include_bytes!("../../assets/apollo-logo.png"),
    ),
    (
        SPINNER_PATH,
        include_bytes!("../../assets/icons/spinner.svg"),
    ),
];

struct IconPack {
    id: IconPackPreference,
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
    source: "https://github.com/lucide-icons/lucide",
    revision: "0.468.0",
    notice: "Lucide and Feather in THIRD_PARTY_NOTICES.md",
    assets: LUCIDE_ASSETS,
    fallbacks: &[],
};

// Only reviewed packs belong here. The other preference IDs are not installed.
const PACKS: &[&IconPack] = &[&LUCIDE];

impl IconPack {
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

fn effective_pack(preference: IconPackPreference) -> &'static IconPack {
    PACKS
        .iter()
        .copied()
        .find(|pack| pack.id == preference && pack.validate().is_ok())
        .unwrap_or(&LUCIDE)
}

pub(super) fn apply_pack(preference: IconPackPreference) {
    ACTIVE_PATHS.with(|paths| *paths.borrow_mut() = resolved_paths(effective_pack(preference)));
}

impl IconRole {
    pub(super) fn path(self) -> &'static str {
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
pub(super) struct Assets;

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
    fn unavailable_preferences_use_lucide_without_changing_fixed_assets() {
        for preference in [
            IconPackPreference::Lucide,
            IconPackPreference::Tabler,
            IconPackPreference::Phosphor,
            IconPackPreference::Iconoir,
            IconPackPreference::Reicon,
        ] {
            apply_pack(preference);
            assert_eq!(effective_pack(preference).id, IconPackPreference::Lucide);
            for &role in IconRole::ALL {
                assert_eq!(role.path(), LUCIDE.asset(role).unwrap().path);
            }
            assert_eq!(IconRole::Edit.path(), "icons/pencil.svg");
            assert_eq!(IconRole::Warning.path(), "icons/alert-circle.svg");
            assert_eq!(IconRole::Cancelled.path(), "icons/minus.svg");
            assert_eq!(asset_bytes(SPINNER_PATH), Some(FIXED_ASSETS[1].1));
        }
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

use crate::state::BRAND_MARK_PATH;
use gpui::{AssetSource, Result, SharedString};
use std::borrow::Cow;

pub struct FontAsset {
    pub name: &'static str,
    pub bytes: &'static [u8],
    pub sha256: &'static str,
}

pub const FONTS: &[FontAsset] = &[
    FontAsset {
        name: "IBMPlexMono-Regular.ttf",
        bytes: include_bytes!("../assets/fonts/IBMPlexMono-Regular.ttf"),
        sha256: "fe11304a5fe956d5744e9b6a246cc83d90425245e75a62230044966ca96a7f50",
    },
    FontAsset {
        name: "IBMPlexMono-Italic.ttf",
        bytes: include_bytes!("../assets/fonts/IBMPlexMono-Italic.ttf"),
        sha256: "8ebe04c8c6cc82f0be19896ddc61d9935cdd0f027b0173c1945b8d247d7dfc2a",
    },
    FontAsset {
        name: "IBMPlexMono-SemiBold.ttf",
        bytes: include_bytes!("../assets/fonts/IBMPlexMono-SemiBold.ttf"),
        sha256: "c9417148ce13f8fa7d2d5c9180bbc141f72aa0d814ffeb280f6904dc2b1bbd7a",
    },
];

macro_rules! icons {
    ($($name:literal),+ $(,)?) => {
        pub const ICON_NAMES: &[&str] = &[$($name),+];
        pub const ICONS: &[(&str, &[u8])] = &[$((concat!("icons/", $name, ".svg"), include_bytes!(concat!("../assets/icons/", $name, ".svg")))),+];
    };
}
icons!(
    "arrow-left",
    "arrow-right",
    "bookmark",
    "bug",
    "chevron-down",
    "chevron-right",
    "circle-check",
    "circle-exclamation-point",
    "circle-x",
    "circle",
    "ellipsis",
    "file-braces",
    "file-code",
    "file-text",
    "file",
    "find-case",
    "find-word",
    "find-regex",
    "find-scope",
    "folder-open",
    "folder-tree",
    "folder",
    "git-branch",
    "info",
    "lightbulb",
    "list-tree",
    "list-todo",
    "loader-circle",
    "lock",
    "panel-left",
    "play",
    "refresh-cw",
    "save",
    "server-off",
    "server",
    "settings",
    "shield-check",
    "shield-exclamation-point",
    "square-terminal",
    "triangle-exclamation-point",
    "x",
    "symbol-class",
    "symbol-interface",
    "symbol-enum",
    "symbol-type",
    "symbol-module",
    "symbol-function",
    "symbol-method",
    "symbol-property",
    "symbol-variable",
    "symbol-constant",
    "symbol-keyword",
    "symbol-snippet",
    "symbol-text",
    "square",
    "plus",
    "minus",
    "globe",
    "package",
    "layers",
    "pause",
    "redo-dot",
    "arrow-down-to-dot",
    "arrow-up-from-dot",
    "search",
    "git-commit-horizontal",
    "flask-conical",
    "maximize-2",
    "minimize-2",
    "unplug",
    "network",
    "highlighting-all",
    "highlighting-syntax",
    "highlighting-none",
    "power-save",
    "coffee",
    "plug",
    "activity",
    "bot",
);

const BRAND_ASSETS: &[(&str, &[u8])] = &[(
    BRAND_MARK_PATH,
    include_bytes!("../assets/brand/tempest-mark.svg"),
)];

pub struct Assets;
impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(ICONS
            .iter()
            .chain(BRAND_ASSETS)
            .find(|(name, _)| *name == path)
            .map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }
    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(ICONS
            .iter()
            .chain(BRAND_ASSETS)
            .filter(|(name, _)| name.starts_with(path))
            .map(|(name, _)| (*name).into())
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{dock::TOOL_WINDOWS, stripe::tool_window_icon};
    use sha2::{Digest, Sha256};

    fn manifest_hash(path: &str) -> Option<&'static str> {
        include_str!("../assets/README.md").lines().find_map(|row| {
            let mut cells = row.split('|').map(str::trim).skip(1);
            if cells.next()? == path {
                cells.nth(2)
            } else {
                None
            }
        })
    }

    #[test]
    fn every_tool_window_icon_is_embedded() {
        let mut missing = Vec::new();
        for spec in TOOL_WINDOWS {
            let path =
                tool_window_icon(spec).unwrap_or_else(|| panic!("{} has no icon path", spec.title));
            if Assets.load(path).unwrap().is_none() {
                missing.push(path);
            }
        }
        assert!(missing.is_empty(), "Assets.load did not find {missing:?}");

        for path in ["icons/bookmark.svg", "icons/list-todo.svg", "icons/bot.svg"] {
            let bytes = Assets.load(path).unwrap().unwrap();
            let actual = format!("{:x}", Sha256::digest(&bytes));
            assert_eq!(manifest_hash(path), Some(actual.as_str()), "{path}");
        }
    }

    #[test]
    fn every_icon_name_in_the_registry_has_an_embedded_svg() {
        assert_eq!(ICON_NAMES.len(), 79);
        for name in ICON_NAMES {
            let path = format!("icons/{name}.svg");
            let data = Assets.load(&path).unwrap().unwrap();
            let svg = std::str::from_utf8(&data).unwrap();
            assert!(
                svg.contains("<svg") && svg.contains("stroke-width=\"1.5\""),
                "{path}"
            );
        }
        assert!(Assets.load("icons/unknown.svg").unwrap().is_none());
    }

    #[test]
    fn status_bar_icons_match_recorded_sha256() {
        for path in ["icons/coffee.svg", "icons/plug.svg", "icons/activity.svg"] {
            let bytes = Assets.load(path).unwrap().unwrap();
            let actual = format!("{:x}", Sha256::digest(&bytes));
            assert_eq!(manifest_hash(path), Some(actual.as_str()), "{path}");
        }
    }

    #[test]
    fn brand_mark_is_embedded_and_recorded() {
        let embedded = Assets.load(BRAND_MARK_PATH).unwrap().unwrap();
        assert!(
            std::str::from_utf8(&embedded)
                .unwrap()
                .contains("currentColor")
        );
        assert_eq!(
            Assets.list("brand/").unwrap(),
            [SharedString::from(BRAND_MARK_PATH)]
        );

        let assets_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
        let fogbow_mark_path = "brand/fogbow-mark.svg";
        for path in [
            BRAND_MARK_PATH,
            "brand/tempest-mark-color.svg",
            "brand/tempest-wordmark.svg",
            "brand/tempest-app-icon.svg",
            fogbow_mark_path,
            "brand/fogbow-mark-color.svg",
            "brand/fogbow-wordmark.svg",
            "brand/fogbow-app-icon.svg",
        ] {
            let bytes = std::fs::read(assets_dir.join(path))
                .unwrap_or_else(|error| panic!("{path}: {error}"));
            if path == BRAND_MARK_PATH {
                assert_eq!(embedded.as_ref(), bytes.as_slice());
            } else if path == fogbow_mark_path {
                assert!(
                    std::str::from_utf8(&bytes)
                        .unwrap()
                        .contains("currentColor")
                );
            }
            let actual = format!("{:x}", Sha256::digest(bytes));
            assert_eq!(manifest_hash(path), Some(actual.as_str()), "{path}");
        }
    }

    #[test]
    fn bundled_font_files_match_recorded_sha256() {
        let manifest = include_str!("../assets/README.md");
        for font in FONTS {
            let hash = format!("{:x}", Sha256::digest(font.bytes));
            assert_eq!(hash, font.sha256, "{}", font.name);
            assert!(
                manifest
                    .lines()
                    .any(|line| line.contains(font.name) && line.contains(&hash))
            );
            assert_eq!(&font.bytes[..4], &[0, 1, 0, 0], "complete TTF");
        }
    }
}

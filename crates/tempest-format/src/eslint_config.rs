use std::{
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};

use serde::Serialize;

use crate::discovery::project_file;

const FLAT: &[&str] = &[
    "eslint.config.js",
    "eslint.config.mjs",
    "eslint.config.cjs",
    "eslint.config.ts",
    "eslint.config.mts",
    "eslint.config.cts",
];
const LEGACY: &[&str] = &[
    ".eslintrc.js",
    ".eslintrc.cjs",
    ".eslintrc.yaml",
    ".eslintrc.yml",
    ".eslintrc.json",
    ".eslintrc",
];

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum EslintConfig {
    Flat,
    Legacy,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct ConfigSources {
    pub kind: EslintConfig,
    pub config_file: PathBuf,
    sources: Vec<Source>,
}

#[derive(Debug, Eq, PartialEq)]
struct Source {
    path: PathBuf,
    modified: Option<SystemTime>,
    len: u64,
}

/// Look for the nearest ESLint config up to the canonical project root.
/// Detection only examines file names and package manifests.
pub fn eslint_config(project_root: &Path, file: &Path) -> Option<EslintConfig> {
    let root = project_root.canonicalize().ok()?;
    let file = project_file(&root, file).ok()?;
    config_sources(&root, &file).map(|config| config.kind)
}

pub(crate) fn config_sources(root: &Path, file: &Path) -> Option<ConfigSources> {
    let mut sources = Vec::new();
    let mut selected = None;
    let mut preferred = None;
    let preferred_kind = installed_eslint_major(root, file).map(|major| {
        if major >= 9 {
            EslintConfig::Flat
        } else {
            EslintConfig::Legacy
        }
    });
    for directory in file.ancestors().skip(1).take_while(|p| p.starts_with(root)) {
        for (kind, names) in [(EslintConfig::Flat, FLAT), (EslintConfig::Legacy, LEGACY)] {
            for name in names {
                let path = directory.join(name);
                if let Some(source) = Source::read(path) {
                    selected.get_or_insert_with(|| (kind, source.path.clone()));
                    if preferred_kind == Some(kind) {
                        preferred.get_or_insert_with(|| (kind, source.path.clone()));
                    }
                    sources.push(source);
                }
            }
        }
        if let Some(manifest) = Source::read(directory.join("package.json")) {
            if (selected.is_none()
                || preferred.is_none() && preferred_kind == Some(EslintConfig::Legacy))
                && has_eslint_config(&manifest.path)
            {
                let kind = EslintConfig::Legacy;
                selected.get_or_insert_with(|| (kind, manifest.path.clone()));
                if preferred_kind == Some(kind) {
                    preferred.get_or_insert_with(|| (kind, manifest.path.clone()));
                }
            }
            sources.push(manifest);
        }
    }
    let (kind, config_file) = preferred.or(selected)?;
    Some(ConfigSources {
        kind,
        config_file,
        sources,
    })
}

fn installed_eslint_major(root: &Path, file: &Path) -> Option<u32> {
    let cwd = file
        .ancestors()
        .skip(1)
        .take_while(|dir| dir.starts_with(root))
        .find(|dir| dir.join("package.json").is_file())
        .unwrap_or(root);
    let manifest = cwd
        .ancestors()
        .take_while(|dir| dir.starts_with(root))
        .map(|dir| dir.join("node_modules/eslint/package.json"))
        .find(|path| path.is_file())?;
    let bytes = fs::read(manifest).ok()?;
    let package: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    package
        .get("version")?
        .as_str()?
        .split('.')
        .next()?
        .parse()
        .ok()
}

impl Source {
    fn read(path: PathBuf) -> Option<Self> {
        let metadata = fs::metadata(&path).ok().filter(fs::Metadata::is_file)?;
        Some(Self {
            path,
            modified: metadata.modified().ok(),
            len: metadata.len(),
        })
    }
}

fn has_eslint_config(path: &Path) -> bool {
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .is_some_and(|manifest| manifest.get("eslintConfig").is_some())
}

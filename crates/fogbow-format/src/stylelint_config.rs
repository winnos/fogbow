use std::path::{Path, PathBuf};

use crate::discovery::{project_file, read_manifest};

const CONFIG_NAMES: &[&str] = &[
    ".stylelintrc",
    ".stylelintrc.json",
    ".stylelintrc.yaml",
    ".stylelintrc.yml",
    ".stylelintrc.js",
    ".stylelintrc.ts",
    ".stylelintrc.cjs",
    ".stylelintrc.mjs",
    "stylelint.config.js",
    "stylelint.config.ts",
    "stylelint.config.cjs",
    "stylelint.config.mjs",
    "stylelint.config.mts",
    "stylelint.config.cts",
];

pub fn is_stylelint_config(name: &str) -> bool {
    name == "package.json" || CONFIG_NAMES.contains(&name)
}

/// Find the nearest Stylelint configuration without executing project code.
pub fn stylelint_config(project_root: &Path, file: &Path) -> Option<PathBuf> {
    let root = project_root.canonicalize().ok()?;
    let file = project_file(&root, file).ok()?;
    config_in_project(&root, &file)
}

pub(crate) fn config_in_project(root: &Path, file: &Path) -> Option<PathBuf> {
    for dir in file
        .ancestors()
        .skip(1)
        .take_while(|dir| dir.starts_with(root))
    {
        let manifest = dir.join("package.json");
        if read_manifest(&manifest).is_some_and(|package| {
            package
                .get("stylelint")
                .is_some_and(|config| !config.is_null())
        }) {
            return Some(manifest);
        }
        if let Some(path) = CONFIG_NAMES
            .iter()
            .map(|name| dir.join(name))
            .find(|path| path.is_file())
        {
            return Some(path);
        }
    }
    None
}

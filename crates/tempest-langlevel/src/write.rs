use std::{borrow::Cow, collections::BTreeMap, fs, io, path::Path};

use serde::Serialize;
use tempest_project::{atomic, jsonc::ConfigError};

use crate::{CONFIG_PATH, LangLevelError, Level, config};

/// Set the project level, or remove it to use the default for unmatched files.
/// Rewrites the project configuration as plain JSON, dropping JSONC comments.
pub fn set_project_level(root: &Path, level: Option<Level>) -> Result<(), LangLevelError> {
    edit(root, |settings| settings.level = level)
}

/// Set or remove one override for a project-relative folder.
/// Rewrites the project configuration as plain JSON, dropping JSONC comments.
pub fn set_folder_level(
    root: &Path,
    folder: &Path,
    level: Option<Level>,
) -> Result<(), LangLevelError> {
    let folder = folder
        .to_str()
        .and_then(config::normalize_folder)
        .ok_or_else(|| LangLevelError::InvalidFolder(folder.to_owned()))?;
    edit(root, |settings| match level {
        Some(level) => {
            settings.folders.insert(folder, level);
        }
        None => {
            settings.folders.remove(&folder);
        }
    })
}

#[derive(Serialize)]
struct Output<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    level: Option<&'static str>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    folders: BTreeMap<Cow<'a, str>, &'static str>,
}

fn edit(root: &Path, update: impl FnOnce(&mut config::Settings)) -> Result<(), LangLevelError> {
    let root = root.canonicalize()?;
    let mut settings = config::read(&root)?;
    update(&mut settings);

    let output = Output {
        level: settings.level.map(Level::name),
        folders: settings
            .folders
            .iter()
            .map(|(folder, level)| (folder.to_string_lossy(), level.name()))
            .collect(),
    };
    let bytes = serde_json::to_vec(&output).map_err(io::Error::from)?;
    let path = root.join(CONFIG_PATH);
    if bytes.len() as u64 > config::MAX_CONFIG_BYTES {
        return Err(LangLevelError::Config(ConfigError::at(
            &path.to_string_lossy(),
            "",
            0,
            "Configuration exceeds 1 MiB",
        )));
    }

    // Use the checked target so existing symlinks stay in place, even when
    // they point at a config file that has yet to be created.
    let destination = config::confined_path(&root, &path)?;
    let parent = destination
        .parent()
        .ok_or_else(|| io::Error::other("Missing configuration parent directory"))?;
    fs::create_dir_all(parent)?;
    atomic::write(&destination, &bytes)?;
    Ok(())
}

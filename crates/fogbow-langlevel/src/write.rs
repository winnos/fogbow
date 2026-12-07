use std::{borrow::Cow, collections::BTreeMap, fs, io, path::Path};

use fogbow_project::{
    atomic,
    jsonc::ConfigError,
    legacy::{check_config_write, config_file},
};
use serde::Serialize;

use crate::{CONFIG_PATH, LangLevelError, Level, config};

/// Set the project level, or remove it to use the default for unmatched files.
/// A changed value rewrites the configuration as plain JSON, dropping JSONC comments.
pub fn set_project_level(root: &Path, level: Option<Level>) -> Result<(), LangLevelError> {
    edit(root, level, |settings, level| {
        std::mem::replace(&mut settings.level, level) != level
    })
}

/// Set or remove one override for a project-relative folder.
/// A changed value rewrites the configuration as plain JSON, dropping JSONC comments.
pub fn set_folder_level(
    root: &Path,
    folder: &Path,
    level: Option<Level>,
) -> Result<(), LangLevelError> {
    let folder = folder
        .to_str()
        .and_then(config::normalize_folder)
        .ok_or_else(|| LangLevelError::InvalidFolder(folder.to_owned()))?;
    edit(root, level, |settings, level| match level {
        Some(level) => settings.folders.insert(folder, level) != Some(level),
        None => settings.folders.remove(&folder).is_some(),
    })
}

#[derive(Serialize)]
struct Output<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    level: Option<&'static str>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    folders: BTreeMap<Cow<'a, str>, &'static str>,
}

fn edit(
    root: &Path,
    level: Option<Level>,
    update: impl FnOnce(&mut config::Settings, Option<Level>) -> bool,
) -> Result<(), LangLevelError> {
    let root = root.canonicalize()?;
    let path = root.join(CONFIG_PATH);
    let directory = config::confined_path(&root, path.parent().expect("configuration directory"))?;
    check_config_write(&root, &directory)?;
    let lock = match fs::File::open(&directory) {
        Ok(directory) => directory,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            if level.is_none() && config_file(&root, CONFIG_PATH) == path {
                return Ok(());
            }
            fs::create_dir_all(&directory)?;
            fs::File::open(&directory)?
        }
        Err(error) => return Err(error.into()),
    };
    // Atomic publication replaces the file inode. The directory stays stable.
    lock.lock()?;
    let mut settings = config::read(&root)?;
    if !update(&mut settings, level) {
        return Ok(());
    }

    let output = Output {
        level: settings.level.map(Level::name),
        folders: settings
            .folders
            .iter()
            .map(|(folder, level)| (folder.to_string_lossy(), level.name()))
            .collect(),
    };
    let bytes = serde_json::to_vec(&output).map_err(io::Error::from)?;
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
    check_config_write(&root, &destination)?;
    let parent = destination
        .parent()
        .ok_or_else(|| io::Error::other("Missing configuration parent directory"))?;
    fs::create_dir_all(parent)?;
    atomic::write(&destination, &bytes)?;
    Ok(())
}

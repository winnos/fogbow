use std::{
    collections::BTreeMap,
    fs, io,
    path::{Component, Path, PathBuf},
};

use tempest_project::jsonc::{self, ConfigError, Ranged, Value};

use crate::{CONFIG_PATH, LangLevelError, Level};

#[derive(Debug, Default)]
pub(crate) struct Settings {
    pub(crate) level: Option<Level>,
    pub(crate) folders: BTreeMap<PathBuf, Level>,
}

pub(crate) fn read(root: &Path) -> Result<Settings, LangLevelError> {
    let path = root.join(CONFIG_PATH);
    let canonical = confined_path(root, &path)?;
    match canonical.metadata() {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Err(io::Error::new(io::ErrorKind::InvalidData, "Expected a file").into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Settings::default()),
        Err(error) => return Err(error.into()),
    }
    let source = fs::read_to_string(canonical)?;
    parse(&path.to_string_lossy(), &source).map_err(LangLevelError::Config)
}

fn parse(file: &str, source: &str) -> Result<Settings, ConfigError> {
    let value = jsonc::parse(file, source)?;
    let object = value.as_object().ok_or_else(|| {
        ConfigError::at(
            file,
            source,
            value.range().start,
            "Expected a configuration object",
        )
    })?;
    let mut settings = Settings::default();
    for property in &object.properties {
        match property.name.as_str() {
            "level" => settings.level = Some(parse_level(file, source, &property.value)?),
            "folders" => {
                let folders = property.value.as_object().ok_or_else(|| {
                    ConfigError::at(
                        file,
                        source,
                        property.value.range().start,
                        "Expected a folders object",
                    )
                })?;
                for folder in &folders.properties {
                    let level = parse_level(file, source, &folder.value)?;
                    settings
                        .folders
                        .insert(PathBuf::from(folder.name.as_str()), level);
                }
            }
            _ => {}
        }
    }
    Ok(settings)
}

fn parse_level(file: &str, source: &str, value: &Value<'_>) -> Result<Level, ConfigError> {
    value
        .as_string_lit()
        .and_then(|name| Level::from_name(&name.value))
        .ok_or_else(|| {
            ConfigError::at(
                file,
                source,
                value.range().start,
                "Expected a language level name",
            )
        })
}

pub(crate) fn confined_path(root: &Path, path: &Path) -> Result<PathBuf, LangLevelError> {
    if !path.is_absolute() {
        return Err(LangLevelError::OutsideProject);
    }
    let path = resolve_path(path, 40)?;
    if !path.starts_with(root) {
        return Err(LangLevelError::OutsideProject);
    }
    Ok(path)
}

fn resolve_path(path: &Path, links_left: u8) -> io::Result<PathBuf> {
    match path.canonicalize() {
        Ok(path) => return Ok(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }

    // Resolve the existing prefix for unsaved files and check the destination
    // of dangling symlinks as well as symlinks whose target exists.
    let mut resolved = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(_) | Component::RootDir => resolved.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                resolved.pop();
            }
            Component::Normal(name) => {
                resolved.push(name);
                match resolved.canonicalize() {
                    Ok(path) => resolved = path,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {
                        match fs::read_link(&resolved) {
                            Ok(target) if links_left > 0 => {
                                resolved.pop();
                                resolved = resolve_path(&resolved.join(target), links_left - 1)?;
                            }
                            Ok(_) => return Err(io::Error::other("Too many symlinks in path")),
                            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                            Err(error) => return Err(error),
                        }
                    }
                    Err(error) => return Err(error),
                }
            }
        }
    }
    Ok(resolved)
}

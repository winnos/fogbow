use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read},
    path::{Component, Path, PathBuf},
};

use tempest_project::jsonc::{self, ConfigError, Ranged, Value};

use crate::{CONFIG_PATH, LangLevelError, Level};

pub(crate) const MAX_CONFIG_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Default)]
pub(crate) struct Settings {
    pub(crate) level: Option<Level>,
    pub(crate) folders: BTreeMap<PathBuf, Level>,
}

pub(crate) fn read(root: &Path) -> Result<Settings, LangLevelError> {
    let path = root.join(CONFIG_PATH);
    let canonical = confined_path(root, &path)?;
    let metadata = match canonical.metadata() {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Settings::default()),
        Err(error) => return Err(error.into()),
    };
    if !metadata.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Expected a file").into());
    }
    let file = path.to_string_lossy();
    let too_large =
        || LangLevelError::Config(ConfigError::at(&file, "", 0, "Configuration exceeds 1 MiB"));
    if metadata.len() > MAX_CONFIG_BYTES {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    fs::File::open(canonical)?
        .take(MAX_CONFIG_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_CONFIG_BYTES {
        return Err(too_large());
    }
    let source = String::from_utf8(bytes).map_err(|error| {
        let offset = error.utf8_error().valid_up_to();
        let prefix = String::from_utf8_lossy(&error.as_bytes()[..offset]);
        LangLevelError::Config(ConfigError::at(&file, &prefix, offset, "Expected UTF-8"))
    })?;
    Config {
        file: &file,
        source: &source,
    }
    .parse()
    .map_err(LangLevelError::Config)
}

struct Config<'a> {
    file: &'a str,
    source: &'a str,
}

impl Config<'_> {
    fn parse(&self) -> Result<Settings, ConfigError> {
        let value = jsonc::parse(self.file, self.source)?;
        let object = value
            .as_object()
            .ok_or_else(|| self.error(&value, "Expected a configuration object"))?;
        let mut level = None;
        let mut folders = None;
        for property in &object.properties {
            let key = property.name.as_str();
            match key {
                "level" if level.is_none() => level = Some(self.level(&property.value)?),
                "folders" if folders.is_none() => folders = Some(self.folders(&property.value)?),
                "level" | "folders" => {
                    return Err(self.error(
                        &property.name,
                        format!("Duplicate configuration key '{key}'"),
                    ));
                }
                _ => {
                    return Err(
                        self.error(&property.name, format!("Unknown configuration key '{key}'"))
                    );
                }
            }
        }
        Ok(Settings {
            level,
            folders: folders.unwrap_or_default(),
        })
    }

    fn folders(&self, value: &Value<'_>) -> Result<BTreeMap<PathBuf, Level>, ConfigError> {
        let object = value
            .as_object()
            .ok_or_else(|| self.error(value, "Expected a folders object"))?;
        let mut folders = BTreeMap::new();
        for property in &object.properties {
            let name = property.name.as_str();
            let path = normalize_folder(name)
                .ok_or_else(|| self.error(&property.name, format!("Invalid folder '{name}'")))?;
            let level = self.level(&property.value)?;
            if folders.insert(path, level).is_some() {
                return Err(self.error(&property.name, format!("Duplicate folder '{name}'")));
            }
        }
        Ok(folders)
    }

    fn level(&self, value: &Value<'_>) -> Result<Level, ConfigError> {
        let name = value
            .as_string_lit()
            .ok_or_else(|| self.error(value, "Expected a language level name"))?;
        Level::from_name(&name.value)
            .ok_or_else(|| self.error(value, format!("Unknown language level '{}'", name.value)))
    }

    fn error(&self, at: &impl Ranged, message: impl Into<String>) -> ConfigError {
        ConfigError::at(self.file, self.source, at.range().start, message)
    }
}

pub(crate) fn normalize_folder(name: &str) -> Option<PathBuf> {
    let name = name.trim_end_matches('/');
    let path = Path::new(name);
    let invalid_segment = name
        .split('/')
        .any(|segment| matches!(segment, "" | "." | "..") || segment.contains(['\\', '\0']));
    if invalid_segment
        || path
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
    {
        return None;
    }
    Some(path.to_owned())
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

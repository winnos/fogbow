use std::{
    fs, io,
    path::{Component, Path, PathBuf},
};

use fogbow_project::{
    TrustStore, atomic,
    jsonc::{self, ConfigError, Ranged},
    legacy,
};

use crate::{
    ResolveError,
    resolve::{config_file, read_config},
};

pub const CONFIG: &str = ".fogbow/resolve.json";
const KEY: &str = "bundlerConfig";

#[derive(Default)]
pub struct ManualConfig {
    pub relative: Option<PathBuf>,
    pub(crate) input: Option<PathBuf>,
}

pub(crate) fn trusted_root(root: &Path, trust: &TrustStore) -> Result<PathBuf, ResolveError> {
    let root = root.canonicalize().map_err(|_| ResolveError::Untrusted)?;
    if !TrustStore::load(trust.directory()).is_trusted(&root) {
        return Err(ResolveError::Untrusted);
    }
    Ok(root)
}

pub fn manual_config(root: &Path, trust: &TrustStore) -> Result<ManualConfig, ResolveError> {
    read(&trusted_root(root, trust)?)
}

pub(crate) fn read(root: &Path) -> Result<ManualConfig, ResolveError> {
    let mut selection = read_selection(root)?;
    if let Some(path) = selection.relative.as_deref() {
        selection.relative = Some(validate(root, path)?);
    }
    Ok(selection)
}

/// The saved text, including a target that may have since disappeared.
pub fn manual_selection(root: &Path, trust: &TrustStore) -> Result<ManualConfig, ResolveError> {
    read_selection(&trusted_root(root, trust)?)
}

fn read_selection(root: &Path) -> Result<ManualConfig, ResolveError> {
    let path = legacy::config_file(root, CONFIG);
    let label = config_label(root, &path);
    let Some(input) = config_path(root, &path, &label)? else {
        return Ok(ManualConfig::default());
    };
    let source = read_config(&input)?;
    let json = parse(&label, &source)?;
    let relative = json
        .as_object()
        .and_then(|object| object.get_string(KEY))
        .map(|string| PathBuf::from(string.value.as_ref()));
    Ok(ManualConfig {
        relative,
        input: Some(path),
    })
}

fn config_label<'a>(root: &Path, path: &'a Path) -> std::borrow::Cow<'a, str> {
    path.strip_prefix(root).unwrap_or(path).to_string_lossy()
}

fn config_path(root: &Path, path: &Path, label: &str) -> Result<Option<PathBuf>, ResolveError> {
    if let Some(file) = config_file(root, path)? {
        return Ok(Some(file));
    }
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(ResolveError::Io(error)),
        Ok(_) => Err(invalid(label, "Expected a regular file inside the project")),
    }
}

fn invalid(path: impl std::fmt::Display, message: &str) -> ResolveError {
    ResolveError::Io(io::Error::new(
        io::ErrorKind::InvalidData,
        format!("{path}: {message}"),
    ))
}

fn validate(root: &Path, path: &Path) -> Result<PathBuf, ResolveError> {
    if path.as_os_str().is_empty()
        || path.components().any(|component| {
            !matches!(
                component,
                Component::Normal(_) | Component::CurDir | Component::ParentDir
            )
        })
        || config_file(root, &root.join(path))?.is_none()
    {
        let path = if path.is_absolute() {
            path.file_name().map(Path::new).unwrap_or(Path::new(CONFIG))
        } else {
            path
        };
        return Err(invalid(
            path.display(),
            "Choose a regular config file inside the project",
        ));
    }
    Ok(path.components().collect())
}

fn parse<'a>(file: &str, source: &'a str) -> Result<jsonc::Value<'a>, ResolveError> {
    let value = jsonc::parse(file, source).map_err(ResolveError::Config)?;
    let error =
        |offset, message| ResolveError::Config(ConfigError::at(file, source, offset, message));
    let object = value
        .as_object()
        .ok_or_else(|| error(value.range().start, "Expected a configuration object"))?;
    for (index, property) in object.properties.iter().enumerate() {
        if property.name.as_str() != KEY {
            return Err(error(property.range.start, "Unknown configuration key"));
        }
        if index != 0 || object.get_string(KEY).is_none() {
            return Err(error(
                property.range.start,
                "Expected one bundlerConfig string",
            ));
        }
    }
    Ok(value)
}

/// Update the project setting atomically, preserving comments around the value.
pub fn write_manual_config(
    root: &Path,
    trust: &TrustStore,
    relative: Option<&Path>,
) -> Result<(), ResolveError> {
    let root = trusted_root(root, trust)?;
    let lock = fs::File::open(&root).map_err(ResolveError::Io)?;
    lock.lock().map_err(ResolveError::Io)?;
    let root = trusted_root(&root, trust)?;
    let value = relative
        .map(|path| validate(&root, path))
        .transpose()?
        .map(|path| serde_json::Value::String(path.to_string_lossy().into_owned()).to_string());
    let path = legacy::config_file(&root, CONFIG);
    let label = config_label(&root, &path);
    let input = config_path(&root, &path, &label)?;
    if input.is_none() && value.is_none() {
        return Ok(());
    }
    let source = input
        .as_deref()
        .map(read_config)
        .transpose()?
        .unwrap_or_else(|| "{\n}\n".into());
    let json = parse(&label, &source)?;
    let object = json.as_object().expect("validated config object");
    let edited = match (object.get(KEY), value) {
        (Some(property), Some(value)) => {
            let range = property.value.range();
            format!("{}{value}{}", &source[..range.start], &source[range.end..])
        }
        (None, Some(value)) => {
            let close = object.range.end - 1;
            let newline = if source.contains("\r\n") {
                "\r\n"
            } else {
                "\n"
            };
            format!(
                "{}{newline}  \"{KEY}\": {value}{newline}{}",
                &source[..close],
                &source[close..]
            )
        }
        (Some(property), None) => {
            let mut edited = source.clone();
            if let Some(comma) = trailing_comma(&source[property.range.end..object.range.end - 1]) {
                edited.remove(property.range.end + comma);
            }
            edited.replace_range(property.range.start..property.range.end, "");
            edited
        }
        (None, None) => return Ok(()),
    };
    parse(CONFIG, &edited)?;
    let path = root.join(CONFIG);
    let parent = path.parent().expect("configuration directory");
    legacy::check_config_write(&root, parent).map_err(ResolveError::Io)?;
    fs::create_dir_all(parent).map_err(ResolveError::Io)?;
    if !parent
        .canonicalize()
        .map_err(ResolveError::Io)?
        .starts_with(&root)
    {
        return Err(invalid(CONFIG, "Settings directory is outside the project"));
    }
    atomic::write(&path, edited.as_bytes()).map_err(ResolveError::Io)
}

fn trailing_comma(mut suffix: &str) -> Option<usize> {
    let length = suffix.len();
    loop {
        suffix = suffix.trim_start();
        if suffix.starts_with(',') {
            return Some(length - suffix.len());
        }
        suffix = if let Some(comment) = suffix.strip_prefix("//") {
            &comment[comment.find(['\n', '\r'])?..]
        } else if let Some(comment) = suffix.strip_prefix("/*") {
            comment.split_once("*/")?.1
        } else {
            return None;
        };
    }
}

use std::{
    fs::File,
    io::{self, Read},
    ops::Range,
    path::Path,
};

use tempest_project::jsonc::{self, ConfigError, Ranged};

use crate::HintError;

const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Section {
    Dependencies,
    DevDependencies,
    PeerDependencies,
    OptionalDependencies,
}

pub(crate) struct Dependency {
    pub(crate) name: String,
    pub(crate) section: Section,
    pub(crate) declared: String,
    pub(crate) declared_range: Range<usize>,
    pub(crate) name_range: Range<usize>,
}

pub(crate) fn read(path: &Path) -> io::Result<String> {
    let metadata = path.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Expected a regular package manifest",
        ));
    }
    if metadata.len() > MAX_MANIFEST_BYTES {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_MANIFEST_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_MANIFEST_BYTES {
        return Err(too_large());
    }
    String::from_utf8(bytes).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

fn too_large() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Package manifest exceeds 1 MiB")
}

pub(crate) fn dependencies(path: &Path) -> Result<Vec<Dependency>, HintError> {
    let source = read(path).map_err(HintError::Io)?;
    dependencies_from_source(path, &source)
}

pub(crate) fn dependencies_from_source(
    path: &Path,
    source: &str,
) -> Result<Vec<Dependency>, HintError> {
    if source.len() as u64 > MAX_MANIFEST_BYTES {
        return Err(HintError::Io(too_large()));
    }
    let file = path.to_string_lossy();
    let at = |offset, message| HintError::Manifest(ConfigError::at(&file, source, offset, message));
    let value = jsonc::parse(&file, source).map_err(HintError::Manifest)?;
    let object = value
        .as_object()
        .ok_or_else(|| at(value.range().start, "Expected a package object"))?;
    let mut dependencies = Vec::new();

    for property in &object.properties {
        let section = match property.name.as_str() {
            "dependencies" => Section::Dependencies,
            "devDependencies" => Section::DevDependencies,
            "peerDependencies" => Section::PeerDependencies,
            "optionalDependencies" => Section::OptionalDependencies,
            _ => continue,
        };
        let entries = property
            .value
            .as_object()
            .ok_or_else(|| at(property.value.range().start, "Expected a dependency object"))?;
        for entry in &entries.properties {
            let version = entry.value.as_string_lit().ok_or_else(|| {
                at(
                    entry.value.range().start,
                    "Expected a dependency version string",
                )
            })?;
            let name = entry.name.range();
            let name_range = if source.as_bytes().get(name.start) == Some(&b'"') {
                name.start + 1..name.end - 1
            } else {
                name.start..name.end
            };
            dependencies.push(Dependency {
                name: entry.name.as_str().to_owned(),
                section,
                declared: version.value.to_string(),
                declared_range: version.range.start + 1..version.range.end - 1,
                name_range,
            });
        }
    }

    Ok(dependencies)
}

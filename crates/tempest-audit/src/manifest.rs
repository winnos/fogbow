use std::{
    collections::BTreeMap,
    fmt,
    fs::File,
    io::{self, Read},
    path::Path,
};

use serde::Deserialize;

use crate::{DeclaredDependency, DependencySection};

const MANIFEST_LIMIT: u64 = 1024 * 1024;

#[derive(Debug)]
pub enum ManifestError {
    Io(io::Error),
    TooLarge,
    Json(serde_json::Error),
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "Could not read package.json: {error}"),
            Self::TooLarge => write!(f, "package.json exceeds {MANIFEST_LIMIT} bytes"),
            Self::Json(error) => write!(f, "Invalid package.json: {error}"),
        }
    }
}

impl std::error::Error for ManifestError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Json(error) => Some(error),
            Self::TooLarge => None,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    #[serde(default)]
    dependencies: BTreeMap<String, String>,
    #[serde(default)]
    dev_dependencies: BTreeMap<String, String>,
    #[serde(default)]
    optional_dependencies: BTreeMap<String, String>,
    #[serde(default)]
    peer_dependencies: BTreeMap<String, String>,
}

/// Read declarations from the package's bounded manifest. If a name is repeated,
/// dependencies, dev, optional and peer take precedence in that order.
pub fn read_declared_dependencies(
    package_dir: &Path,
) -> Result<BTreeMap<String, DeclaredDependency>, ManifestError> {
    let manifest: Manifest =
        serde_json::from_slice(&read_bytes(package_dir)?).map_err(ManifestError::Json)?;
    let mut declarations = BTreeMap::new();
    for (section, dependencies) in [
        (DependencySection::Dependencies, manifest.dependencies),
        (DependencySection::Dev, manifest.dev_dependencies),
        (DependencySection::Optional, manifest.optional_dependencies),
        (DependencySection::Peer, manifest.peer_dependencies),
    ] {
        for (name, declared) in dependencies {
            declarations
                .entry(name.clone())
                .or_insert(DeclaredDependency {
                    name,
                    section,
                    declared,
                });
        }
    }
    Ok(declarations)
}

#[cfg(unix)]
pub(crate) fn read_package_manager(package_dir: &Path) -> Option<String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ManagerDeclaration {
        package_manager: Option<String>,
    }

    serde_json::from_slice::<ManagerDeclaration>(&read_bytes(package_dir).ok()?)
        .ok()?
        .package_manager
}

fn read_bytes(package_dir: &Path) -> Result<Vec<u8>, ManifestError> {
    let mut bytes = Vec::new();
    File::open(package_dir.join("package.json"))
        .and_then(|file| file.take(MANIFEST_LIMIT + 1).read_to_end(&mut bytes))
        .map_err(ManifestError::Io)?;
    if bytes.len() as u64 > MANIFEST_LIMIT {
        return Err(ManifestError::TooLarge);
    }
    Ok(bytes)
}

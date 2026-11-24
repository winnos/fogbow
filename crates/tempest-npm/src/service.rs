use std::{
    fmt, io,
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

use tempest_project::{TrustStore, jsonc::ConfigError};

use crate::{
    Installed, Section, SpecKind,
    cache::Cache,
    installed,
    manifest::{self, Dependency},
    npmrc::{DEFAULT_REGISTRY, Npmrc},
    spec::{Spec, valid_package_name},
};

type EnvLookup = dyn Fn(&str) -> Option<String> + Send + Sync;

pub struct Options {
    pub cache_dir: PathBuf,
    pub network: bool,
    pub user_npmrc: Option<PathBuf>,
    pub env: Arc<EnvLookup>,
    pub clock: Arc<dyn Fn() -> SystemTime + Send + Sync>,
}

pub struct HintRequest<'a> {
    pub project_root: &'a Path,
    pub manifest: &'a Path,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Freshness {
    Fresh,
    Stale,
    Offline { fetched_at: SystemTime },
    Missing,
    Unavailable(Reason),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Reason {
    UnsupportedAuth,
    InsecureRegistryWithToken,
    NotFound,
    Unauthorized,
    InvalidName,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Hint {
    pub name: String,
    pub section: Section,
    pub declared: String,
    /// Byte range of the version string contents in the original manifest.
    pub declared_range: Range<usize>,
    pub spec: SpecKind,
    pub latest: Option<String>,
    pub compatible: Option<String>,
    pub installed: Installed,
    pub freshness: Freshness,
    pub private_registry: bool,
    pub upgrade_fix_allowed: bool,
}

#[derive(Debug)]
pub enum HintError {
    Io(io::Error),
    Manifest(ConfigError),
    OutsideProject,
}

impl fmt::Display for HintError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => error.fmt(f),
            Self::Manifest(error) => error.fmt(f),
            Self::OutsideProject => f.write_str("Package manifest is outside the project"),
        }
    }
}

impl std::error::Error for HintError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Manifest(error) => Some(error),
            Self::OutsideProject => None,
        }
    }
}

pub struct NpmHints {
    cache: Cache,
    user_npmrc: Option<PathBuf>,
    env: Arc<EnvLookup>,
}

impl NpmHints {
    /// Opens the cache for offline hints. `options.network` must be false.
    pub fn new(options: Options) -> io::Result<Self> {
        if options.network {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "This version of npm hints supports offline mode only",
            ));
        }
        let cache = Cache::new(options.cache_dir, options.clock)?;
        Ok(Self {
            cache,
            user_npmrc: options.user_npmrc,
            env: options.env,
        })
    }

    /// Reads dependency hints from the local filesystem.
    pub fn hints(
        &self,
        request: &HintRequest<'_>,
        trust: &TrustStore,
    ) -> Result<Vec<Hint>, HintError> {
        let root = request.project_root.canonicalize().map_err(HintError::Io)?;
        let path = request.manifest.canonicalize().map_err(HintError::Io)?;
        let dir = path
            .parent()
            .filter(|dir| dir.starts_with(&root))
            .ok_or(HintError::OutsideProject)?;
        let dependencies = manifest::dependencies(&path)?;
        let npmrc = Npmrc::load(
            &root,
            dir,
            self.user_npmrc.as_deref(),
            self.env.as_ref(),
            trust,
        );
        Ok(dependencies
            .into_iter()
            .map(|dependency| self.hint(dependency, &root, dir, &npmrc))
            .collect())
    }

    fn hint(&self, dependency: Dependency, root: &Path, dir: &Path, npmrc: &Npmrc) -> Hint {
        let spec = Spec::parse(&dependency.declared);
        let package = spec.package_name(&dependency.name);
        let mut hint = Hint {
            name: dependency.name.clone(),
            section: dependency.section,
            declared: dependency.declared.clone(),
            declared_range: dependency.declared_range,
            spec: spec.kind(),
            latest: None,
            compatible: None,
            installed: Installed::NotInstalled,
            freshness: Freshness::Missing,
            private_registry: false,
            upgrade_fix_allowed: false,
        };
        if !valid_package_name(&dependency.name) || !valid_package_name(package) {
            hint.freshness = Freshness::Unavailable(Reason::InvalidName);
            return hint;
        }

        let selector = spec.selector();
        hint.installed = installed::find(root, dir, &dependency.name, selector);
        if let Some(selector) = selector {
            let registry = npmrc.registry(package);
            hint.private_registry = registry != DEFAULT_REGISTRY;
            hint.upgrade_fix_allowed = !hint.private_registry;
            if let Some(entry) = self.cache.read(registry, package) {
                hint.compatible = selector.compatible(&entry.versions, &entry.dist_tags);
                hint.latest = entry.dist_tags.get("latest").cloned();
                hint.freshness = Freshness::Offline {
                    fetched_at: entry.fetched_at,
                };
            }
        }
        hint
    }
}

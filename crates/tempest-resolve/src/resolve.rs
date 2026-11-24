use std::{
    fmt, io,
    ops::Range,
    path::{Component, Path, PathBuf},
};

use tempest_project::{TrustStore, jsonc::ConfigError};

use crate::tsconfig;

pub struct ResolveRequest<'a> {
    pub project_root: &'a Path,
    pub importer: &'a Path,
    pub specifier: &'a str,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Via {
    TsconfigPaths { config: PathBuf },
    BaseUrl { config: PathBuf },
    BundlerAlias { config: PathBuf },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Unsupported {
    pub config: PathBuf,
    pub key: Option<String>,
    pub range: Range<usize>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Resolution {
    pub path: PathBuf,
    pub via: Via,
}

#[derive(Debug)]
pub enum ResolveError {
    Untrusted,
    /// No rule produced an existing file. `unsupported` lists unreadable alias entries.
    NotFound {
        unsupported: Vec<Unsupported>,
    },
    Config(ConfigError),
    Io(io::Error),
}

impl fmt::Display for ResolveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Untrusted => f.write_str("Project is not trusted"),
            Self::NotFound { .. } => f.write_str("No import alias resolved to a file"),
            Self::Config(error) => error.fmt(f),
            Self::Io(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for ResolveError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Config(error) => Some(error),
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

/// Resolve an import using configuration from a currently trusted project.
pub fn resolve(
    request: &ResolveRequest<'_>,
    trust: &TrustStore,
) -> Result<Resolution, ResolveError> {
    let root = request
        .project_root
        .canonicalize()
        .map_err(|_| ResolveError::Untrusted)?;
    if !TrustStore::load(trust.directory()).is_trusted(&root) {
        return Err(ResolveError::Untrusted);
    }

    let not_found = || ResolveError::NotFound {
        unsupported: Vec::new(),
    };
    if !matches!(
        Path::new(request.specifier).components().next(),
        Some(Component::Normal(_))
    ) {
        return Err(not_found());
    }
    let importer = request.importer.canonicalize().map_err(ResolveError::Io)?;
    let directory = importer
        .parent()
        .filter(|dir| dir.starts_with(&root))
        .ok_or_else(not_found)?;

    let options = tsconfig::discover(&root, directory)?;
    options
        .resolve_paths(request.specifier)
        .or_else(|| options.resolve_base_url(request.specifier))
        .ok_or_else(not_found)
}

use std::{
    fmt,
    fs::File,
    io::{self, Read},
    ops::Range,
    path::{Component, Path, PathBuf},
};

use tempest_project::{TrustStore, jsonc::ConfigError};

use crate::{bundler, tsconfig};

const MAX_CONFIG_BYTES: u64 = 1024 * 1024;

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
    /// No rule produced an existing file. `unsupported` lists alias entries
    /// that could not be read statically.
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
    if let Some(resolution) = options.resolve_paths(request.specifier) {
        return Ok(resolution);
    }
    let mut unsupported = Vec::new();
    bundler::resolve(&root, directory, request.specifier, &mut unsupported)?
        .or_else(|| options.resolve_base_url(request.specifier))
        .ok_or(ResolveError::NotFound { unsupported })
}

pub(crate) fn config_file(root: &Path, path: &Path) -> Result<Option<PathBuf>, ResolveError> {
    let canonical = match path.canonicalize() {
        Ok(canonical) => canonical,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(ResolveError::Io(error)),
    };
    if !canonical.starts_with(root) {
        return Ok(None);
    }
    let metadata = canonical.metadata().map_err(ResolveError::Io)?;
    Ok(metadata.is_file().then_some(canonical))
}

pub(crate) fn read_config(path: &Path) -> Result<String, ResolveError> {
    let mut source = String::new();
    File::open(path)
        .and_then(|file| file.take(MAX_CONFIG_BYTES + 1).read_to_string(&mut source))
        .map_err(ResolveError::Io)?;
    if source.len() as u64 > MAX_CONFIG_BYTES {
        return Err(ResolveError::Io(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Configuration exceeds 1 MiB: {}", path.display()),
        )));
    }
    Ok(source)
}

//! Resolve a project file's framework without executing project code.

mod detect;

use std::{
    fmt, fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Framework {
    Vue,
    Angular,
    React,
    Svelte,
    Astro,
}

impl Framework {
    pub fn name(self) -> &'static str {
        match self {
            Self::Vue => "vue",
            Self::Angular => "angular",
            Self::React => "react",
            Self::Svelte => "svelte",
            Self::Astro => "astro",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "vue" => Some(Self::Vue),
            "angular" => Some(Self::Angular),
            "react" => Some(Self::React),
            "svelte" => Some(Self::Svelte),
            "astro" => Some(Self::Astro),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Source {
    Extension,
    Manifest(PathBuf),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Resolved {
    pub framework: Framework,
    pub source: Source,
}

#[derive(Debug)]
pub enum FrameworksError {
    OutsideProject,
    Io(io::Error),
}

impl fmt::Display for FrameworksError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutsideProject => f.write_str("Path is outside the project"),
            Self::Io(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for FrameworksError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::OutsideProject => None,
            Self::Io(error) => Some(error),
        }
    }
}

#[derive(Debug)]
pub struct Frameworks {
    root: PathBuf,
}

impl Frameworks {
    /// Auto-detection only. Reads no framework configuration file.
    pub fn auto(project_root: &Path) -> Result<Self, FrameworksError> {
        let root = project_root.canonicalize().map_err(FrameworksError::Io)?;
        Ok(Self { root })
    }

    /// Resolve an absolute file path, including a file that has yet to be saved.
    pub fn resolve(&self, path: &Path) -> Result<Option<Resolved>, FrameworksError> {
        if !path.is_absolute() {
            return Err(FrameworksError::OutsideProject);
        }
        let path = detect::resolve_path(path).map_err(FrameworksError::Io)?;
        if !path.starts_with(&self.root) {
            return Err(FrameworksError::OutsideProject);
        }
        Ok(detect::framework(&self.root, &path))
    }
}

fn read_bounded(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let metadata = path.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Expected a file",
        ));
    }
    let too_large = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("File exceeds {limit} bytes"),
        )
    };
    if metadata.len() > limit {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(too_large());
    }
    Ok(bytes)
}

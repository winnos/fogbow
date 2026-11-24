use std::{
    fmt,
    fs::{self, File},
    io::{self, Read},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

use serde_json::Value;

const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RunnerKind {
    Jest,
    Vitest,
}

impl RunnerKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Jest => "jest",
            Self::Vitest => "vitest",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Runner {
    pub kind: RunnerKind,
    pub package_dir: PathBuf,
    pub bin: Option<PathBuf>,
}

#[derive(Debug)]
pub enum DetectError {
    OutsideProject,
    Io(io::Error),
}

impl fmt::Display for DetectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutsideProject => f.write_str("Package is outside the project"),
            Self::Io(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for DetectError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::OutsideProject => None,
        }
    }
}

/// Find a package's test runner without executing project code.
pub fn detect(project_root: &Path, package_dir: &Path) -> Result<Option<Runner>, DetectError> {
    let root = project_root.canonicalize().map_err(DetectError::Io)?;
    let package_dir = package_dir.canonicalize().map_err(DetectError::Io)?;
    if !package_dir.starts_with(&root) {
        return Err(DetectError::OutsideProject);
    }
    let dirs = package_dir
        .ancestors()
        .take_while(|dir| dir.starts_with(&root));
    let find_bin = |kind| dirs.clone().find_map(|dir| binary(dir, kind));
    let resolved = match dirs.clone().find_map(declaration) {
        Some(kind) => Some((kind, find_bin(kind))),
        None => [RunnerKind::Vitest, RunnerKind::Jest]
            .into_iter()
            .find_map(|kind| find_bin(kind).map(|bin| (kind, Some(bin)))),
    };
    Ok(resolved.map(|(kind, bin)| Runner {
        kind,
        package_dir,
        bin,
    }))
}

fn declaration(dir: &Path) -> Option<RunnerKind> {
    let path = dir.join("package.json");
    let metadata = fs::metadata(&path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_MANIFEST_BYTES {
        return None;
    }
    let mut bytes = Vec::new();
    File::open(path)
        .ok()?
        .take(MAX_MANIFEST_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_MANIFEST_BYTES {
        return None;
    }
    let manifest: Value = serde_json::from_slice(&bytes).ok()?;
    [RunnerKind::Vitest, RunnerKind::Jest]
        .into_iter()
        .find(|kind| {
            ["dependencies", "devDependencies"]
                .into_iter()
                .any(|section| {
                    manifest
                        .get(section)
                        .and_then(|deps| deps.get(kind.name()))
                        .is_some_and(Value::is_string)
                })
        })
}

fn binary(dir: &Path, kind: RunnerKind) -> Option<PathBuf> {
    let path = dir.join("node_modules/.bin").join(kind.name());
    let metadata = fs::metadata(&path).ok()?;
    (metadata.is_file() && metadata.permissions().mode() & 0o111 != 0).then_some(path)
}

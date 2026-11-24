use std::{
    fmt,
    fs::{self, File},
    io::{self, Read},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

use serde_json::Value;

const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
const PRECEDENCE: &[RunnerKind] = &[
    RunnerKind::Vitest,
    RunnerKind::Jest,
    RunnerKind::Karma,
    RunnerKind::Mocha,
    RunnerKind::Playwright,
    RunnerKind::Cypress,
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RunnerKind {
    Jest,
    Vitest,
    Karma,
    Mocha,
    Playwright,
    Cypress,
}

impl RunnerKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Jest => "jest",
            Self::Vitest => "vitest",
            Self::Karma => "karma",
            Self::Mocha => "mocha",
            Self::Playwright => "playwright",
            Self::Cypress => "cypress",
        }
    }

    pub fn package(self) -> &'static str {
        match self {
            Self::Playwright => "@playwright/test",
            _ => self.name(),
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
    let (root, package_dir) = canonical_package(project_root, package_dir)?;
    let resolved = {
        let dirs = ancestry(&root, &package_dir);
        let find_bin = |kind: RunnerKind| dirs.clone().find_map(|dir| binary(dir, kind.name()));
        match dirs
            .clone()
            .find_map(|dir| declaration(dir).into_iter().next())
        {
            Some(kind) => Some((kind, find_bin(kind))),
            None => PRECEDENCE
                .iter()
                .copied()
                .find_map(|kind| find_bin(kind).map(|bin| (kind, Some(bin)))),
        }
    };
    Ok(resolved.map(|(kind, bin)| Runner {
        kind,
        package_dir,
        bin,
    }))
}

/// List each declared or installed runner within the project, in precedence order.
pub fn detect_all(project_root: &Path, package_dir: &Path) -> Result<Vec<Runner>, DetectError> {
    let (root, package_dir) = canonical_package(project_root, package_dir)?;
    let dirs = ancestry(&root, &package_dir);
    let declared: Vec<_> = dirs.clone().flat_map(declaration).collect();
    Ok(PRECEDENCE
        .iter()
        .copied()
        .filter_map(|kind| {
            let bin = dirs.clone().find_map(|dir| binary(dir, kind.name()));
            (bin.is_some() || declared.contains(&kind)).then(|| Runner {
                kind,
                bin,
                package_dir: package_dir.clone(),
            })
        })
        .collect())
}

fn canonical_package(
    project_root: &Path,
    package_dir: &Path,
) -> Result<(PathBuf, PathBuf), DetectError> {
    let root = project_root.canonicalize().map_err(DetectError::Io)?;
    let package_dir = package_dir.canonicalize().map_err(DetectError::Io)?;
    if !package_dir.starts_with(&root) {
        return Err(DetectError::OutsideProject);
    }
    Ok((root, package_dir))
}

pub(crate) fn ancestry<'a>(
    root: &'a Path,
    package_dir: &'a Path,
) -> impl Iterator<Item = &'a Path> + Clone {
    package_dir
        .ancestors()
        .take_while(move |dir| dir.starts_with(root))
}

fn declaration(dir: &Path) -> Vec<RunnerKind> {
    let Some(manifest) = read_manifest(dir) else {
        return Vec::new();
    };
    PRECEDENCE
        .iter()
        .copied()
        .filter(|kind| {
            ["dependencies", "devDependencies"]
                .into_iter()
                .any(|section| {
                    manifest
                        .get(section)
                        .and_then(|deps| deps.get(kind.package()))
                        .is_some_and(Value::is_string)
                })
        })
        .collect()
}

fn read_manifest(dir: &Path) -> Option<Value> {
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
    serde_json::from_slice(&bytes).ok()
}

pub(crate) fn binary(dir: &Path, name: &str) -> Option<PathBuf> {
    let path = dir.join("node_modules/.bin").join(name);
    let metadata = fs::metadata(&path).ok()?;
    (metadata.is_file() && metadata.permissions().mode() & 0o111 != 0).then_some(path)
}

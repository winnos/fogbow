use std::{ffi::OsString, fs::File, io::Read, path::Path};

use crate::scripts::with_manifest;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PackageManager {
    Npm,
    Pnpm,
    Yarn,
    Bun,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum YarnFlavor {
    Classic,
    Berry,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Detected {
    pub manager: PackageManager,
    pub yarn: Option<YarnFlavor>,
}

impl Detected {
    fn new(manager: PackageManager) -> Self {
        Self {
            manager,
            yarn: (manager == PackageManager::Yarn).then_some(YarnFlavor::Classic),
        }
    }

    fn yarn(flavor: YarnFlavor) -> Self {
        Self {
            manager: PackageManager::Yarn,
            yarn: Some(flavor),
        }
    }

    pub fn label(self) -> &'static str {
        match self.manager {
            PackageManager::Npm => "npm",
            PackageManager::Pnpm => "pnpm",
            PackageManager::Yarn if self.yarn == Some(YarnFlavor::Berry) => "Yarn Berry",
            PackageManager::Yarn => "Yarn Classic",
            PackageManager::Bun => "Bun",
        }
    }
}

/// Resolve the nearest manifest declaration or lockfile within the project.
pub fn detect(package_dir: &Path, project_root: &Path) -> Detected {
    match (package_dir.canonicalize(), project_root.canonicalize()) {
        (Ok(package), Ok(root)) => detect_canonical(&package, &root),
        _ => Detected::new(PackageManager::Npm),
    }
}

pub fn detect_package_manager(package_dir: &Path, project_root: &Path) -> PackageManager {
    detect(package_dir, project_root).manager
}

pub(crate) fn detect_within_project(package_dir: &Path, project_root: &Path) -> PackageManager {
    detect_canonical(package_dir, project_root).manager
}

fn detect_canonical(package_dir: &Path, project_root: &Path) -> Detected {
    use PackageManager::*;
    let mut berry_marker = false;
    for dir in package_dir
        .ancestors()
        .take_while(|dir| dir.starts_with(project_root))
    {
        let declared = with_manifest(dir, |manifest| {
            let value = &manifest.as_object()?.get_string("packageManager")?.value;
            let (name, version) = value.split_once('@').unwrap_or((value, ""));
            Some(match name {
                "npm" => Detected::new(Npm),
                "pnpm" => Detected::new(Pnpm),
                "yarn" => Detected::yarn(declared_yarn_flavor(version)),
                "bun" => Detected::new(Bun),
                _ => return None,
            })
        });
        if let Some(declared) = declared {
            return declared;
        }
        let lock = [
            ("pnpm-lock.yaml", Pnpm),
            ("yarn.lock", Yarn),
            ("bun.lock", Bun),
            ("bun.lockb", Bun),
            ("package-lock.json", Npm),
            ("npm-shrinkwrap.json", Npm),
        ]
        .into_iter()
        .find_map(|(file, manager)| dir.join(file).is_file().then_some(manager));
        match lock {
            Some(Yarn) => return Detected::yarn(yarn_lock_flavor(dir)),
            Some(manager) => return Detected::new(manager),
            None => berry_marker |= has_berry_marker(dir),
        }
    }
    if berry_marker {
        Detected::yarn(YarnFlavor::Berry)
    } else {
        Detected::new(Npm)
    }
}

fn declared_yarn_flavor(version: &str) -> YarnFlavor {
    let version = version.strip_prefix('v').unwrap_or(version);
    let version = version.split('+').next().unwrap_or_default();
    let major = version
        .split('.')
        .next()
        .and_then(|word| word.parse::<u64>().ok());
    if major.is_some_and(|major| major >= 2) {
        YarnFlavor::Berry
    } else {
        YarnFlavor::Classic
    }
}

fn has_berry_marker(dir: &Path) -> bool {
    [".yarnrc.yml", ".pnp.cjs"]
        .into_iter()
        .any(|file| dir.join(file).is_file())
}

fn yarn_lock_flavor(dir: &Path) -> YarnFlavor {
    if has_berry_marker(dir) || dir.join(".pnp.loader.mjs").is_file() {
        return YarnFlavor::Berry;
    }
    let mut prefix = Vec::new();
    if let Ok(file) = File::open(dir.join("yarn.lock")) {
        let _ = file.take(1024).read_to_end(&mut prefix);
    }
    if String::from_utf8_lossy(&prefix)
        .lines()
        .any(|line| line.starts_with("__metadata:"))
    {
        YarnFlavor::Berry
    } else {
        // Both the v1 header and an unrecognized header select Classic.
        YarnFlavor::Classic
    }
}

/// Build the executable name and arguments for a package script.
pub fn command_line(
    manager: PackageManager,
    script: &str,
) -> Option<(&'static str, Vec<OsString>)> {
    if script.is_empty() || script.starts_with('-') {
        return None;
    }
    let executable = match manager {
        PackageManager::Npm => "npm",
        PackageManager::Pnpm => "pnpm",
        PackageManager::Yarn => "yarn",
        PackageManager::Bun => "bun",
    };
    Some((executable, vec!["run".into(), script.into()]))
}

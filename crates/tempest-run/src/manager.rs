use std::{ffi::OsString, path::Path};

use crate::scripts::with_manifest;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PackageManager {
    Npm,
    Pnpm,
    Yarn,
    Bun,
}

/// Resolve the nearest manifest declaration or lockfile within the project.
pub fn detect_package_manager(package_dir: &Path, project_root: &Path) -> PackageManager {
    match (package_dir.canonicalize(), project_root.canonicalize()) {
        (Ok(package), Ok(root)) => detect_within_project(&package, &root),
        _ => PackageManager::Npm,
    }
}

pub(crate) fn detect_within_project(package_dir: &Path, project_root: &Path) -> PackageManager {
    package_dir
        .ancestors()
        .take_while(|dir| dir.starts_with(project_root))
        .find_map(|dir| {
            let declared = with_manifest(dir, |manifest| {
                let value = &manifest.as_object()?.get_string("packageManager")?.value;
                let name = value.split('@').next()?;
                match name {
                    "npm" => Some(PackageManager::Npm),
                    "pnpm" => Some(PackageManager::Pnpm),
                    "yarn" => Some(PackageManager::Yarn),
                    "bun" => Some(PackageManager::Bun),
                    _ => None,
                }
            });
            declared.or_else(|| {
                [
                    ("pnpm-lock.yaml", PackageManager::Pnpm),
                    ("yarn.lock", PackageManager::Yarn),
                    ("bun.lock", PackageManager::Bun),
                    ("bun.lockb", PackageManager::Bun),
                    ("package-lock.json", PackageManager::Npm),
                    ("npm-shrinkwrap.json", PackageManager::Npm),
                ]
                .into_iter()
                .find_map(|(file, manager)| dir.join(file).is_file().then_some(manager))
            })
        })
        .unwrap_or(PackageManager::Npm)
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

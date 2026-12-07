use std::{
    ffi::OsStr,
    fs,
    io::{self, ErrorKind},
    path::{Path, PathBuf},
};

pub const CONFIG_DIR: &str = ".fogbow";
const LEGACY_CONFIG_DIR: &str = ".tempest";

/// Read the current environment variable first. Empty values count as unset.
pub fn env_or_legacy<T: AsRef<OsStr>>(
    lookup: impl Fn(&str) -> Option<T>,
    current: &str,
    legacy: &str,
) -> Option<T> {
    let nonempty = |name| lookup(name).filter(|value| !value.as_ref().is_empty());
    nonempty(current).or_else(|| nonempty(legacy))
}

/// Select the file to read. The name can include the current config directory.
pub fn config_file(root: &Path, name: &str) -> PathBuf {
    let name = config_name(name);
    let current = root.join(CONFIG_DIR).join(name);
    let legacy = root.join(LEGACY_CONFIG_DIR).join(name);
    if !present(&current) && present(&legacy) {
        legacy
    } else {
        current
    }
}

/// Match a project-relative configuration path under either directory.
pub fn is_config_path(relative: &Path, name: &str) -> bool {
    let name = config_name(name);
    [CONFIG_DIR, LEGACY_CONFIG_DIR]
        .into_iter()
        .any(|directory| {
            relative
                .strip_prefix(directory)
                .is_ok_and(|path| path == name)
        })
}

/// A destination reached through symlinks must still keep the legacy directory read-only.
pub fn check_config_write(root: &Path, destination: &Path) -> io::Result<()> {
    let legacy = root.join(LEGACY_CONFIG_DIR);
    let resolved = crate::resolve_path(destination)?;
    if resolved.starts_with(&legacy)
        || legacy
            .canonicalize()
            .is_ok_and(|legacy| resolved.starts_with(legacy))
    {
        return Err(io::Error::other(format!(
            "Configuration destination is inside the legacy directory {}",
            legacy.display(),
        )));
    }
    Ok(())
}

fn config_name(name: &str) -> &Path {
    let path = Path::new(name);
    path.strip_prefix(CONFIG_DIR).unwrap_or(path)
}

fn present(path: &Path) -> bool {
    // A broken link or unreadable entry must still take precedence.
    !matches!(fs::symlink_metadata(path), Err(error) if error.kind() == ErrorKind::NotFound)
}

#[cfg(test)]
mod tests {
    use super::env_or_legacy;

    #[test]
    fn legacy_env_is_used_only_when_the_current_value_is_unset_or_empty() {
        let read = |current, legacy| {
            env_or_legacy(
                |key| match key {
                    "NEW" => current,
                    "OLD" => legacy,
                    _ => None,
                },
                "NEW",
                "OLD",
            )
        };
        assert_eq!(read(Some("current"), Some("legacy")), Some("current"));
        assert_eq!(read(None, Some("legacy")), Some("legacy"));
        assert_eq!(read(Some(""), Some("legacy")), Some("legacy"));
        assert_eq!(read(None, Some("")), None);
    }
}

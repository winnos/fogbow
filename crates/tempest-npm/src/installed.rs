use std::path::Path;

use tempest_project::jsonc;

use crate::{manifest, spec::Selector};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Installed {
    NotInstalled,
    Version {
        version: String,
        /// Unknown when the declared dist-tag's version is unavailable.
        satisfies: Option<bool>,
    },
}

pub(crate) fn find(
    root: &Path,
    manifest_dir: &Path,
    name: &str,
    selector: Option<&Selector<'_>>,
    compatible: Option<&str>,
) -> Installed {
    manifest_dir
        .ancestors()
        .take_while(|dir| dir.starts_with(root))
        .find_map(|dir| {
            version(
                root,
                &dir.join("node_modules").join(name).join("package.json"),
            )
        })
        .map_or(Installed::NotInstalled, |version| Installed::Version {
            satisfies: selector.map_or(Some(true), |selector| {
                selector.satisfies(&version, compatible)
            }),
            version,
        })
}

fn version(root: &Path, path: &Path) -> Option<String> {
    let path = path.canonicalize().ok()?;
    if !path.starts_with(root) {
        return None;
    }
    let source = manifest::read(&path).ok()?;
    let value = jsonc::parse(&path.to_string_lossy(), &source).ok()?;
    let version = value.as_object()?.get_string("version")?;
    Some(version.value.to_string())
}

use std::{
    fs, io,
    path::{Component, Path, PathBuf},
};

use serde_json::Value;

use crate::{Framework, Resolved, Source, read_bounded};

const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
const PRECEDENCE: &[(Framework, &[&str])] = &[
    (Framework::Astro, &["astro"]),
    (Framework::Angular, &["@angular/core"]),
    (Framework::Svelte, &["svelte", "@sveltejs/kit"]),
    (Framework::Vue, &["vue", "nuxt"]),
    (Framework::React, &["react", "next"]),
];

pub(crate) fn framework(root: &Path, path: &Path) -> Option<Resolved> {
    let extension = match path.extension().and_then(|value| value.to_str()) {
        Some("vue") => Some(Framework::Vue),
        Some("svelte") => Some(Framework::Svelte),
        Some("astro") => Some(Framework::Astro),
        _ => None,
    };
    if let Some(framework) = extension {
        return Some(Resolved {
            framework,
            source: Source::Extension,
        });
    }

    path.parent()?
        .ancestors()
        .take_while(|dir| dir.starts_with(root))
        .find_map(|dir| {
            let manifest = dir.join("package.json");
            let canonical = manifest.canonicalize().ok()?;
            if !canonical.starts_with(root) {
                return None;
            }
            let bytes = read_bounded(&canonical, MAX_MANIFEST_BYTES).ok()?;
            let value = serde_json::from_slice(&bytes).ok()?;
            declared_framework(&value).map(|framework| Resolved {
                framework,
                source: Source::Manifest(manifest),
            })
        })
}

fn declared_framework(manifest: &Value) -> Option<Framework> {
    PRECEDENCE.iter().find_map(|(framework, packages)| {
        ["dependencies", "devDependencies", "peerDependencies"]
            .into_iter()
            .filter_map(|name| manifest.get(name))
            .any(|section| {
                packages
                    .iter()
                    .any(|name| section.get(name).is_some_and(Value::is_string))
            })
            .then_some(*framework)
    })
}

pub(crate) fn resolve_path(path: &Path) -> io::Result<PathBuf> {
    resolve_path_with_links(path, 40)
}

fn resolve_path_with_links(path: &Path, links_left: u8) -> io::Result<PathBuf> {
    match path.canonicalize() {
        Ok(path) => return Ok(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }

    // Canonicalize the existing prefix even for paths to unsaved files. A
    // dangling symlink still has a destination that must be checked for escape.
    let mut resolved = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(_) | Component::RootDir => resolved.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                resolved.pop();
            }
            Component::Normal(name) => {
                resolved.push(name);
                match resolved.canonicalize() {
                    Ok(path) => resolved = path,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {
                        match fs::read_link(&resolved) {
                            Ok(target) if links_left > 0 => {
                                resolved.pop();
                                resolved = resolve_path_with_links(
                                    &resolved.join(target),
                                    links_left - 1,
                                )?;
                            }
                            Ok(_) => return Err(io::Error::other("Too many symlinks in path")),
                            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                            Err(error) => return Err(error),
                        }
                    }
                    Err(error) => return Err(error),
                }
            }
        }
    }
    Ok(resolved)
}

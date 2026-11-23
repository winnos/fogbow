use std::{
    collections::HashSet,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
};

use tempest_project::jsonc::{self, Value};

const MANIFEST_BYTES: u64 = 1024 * 1024;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Script {
    pub name: String,
    pub command: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Package {
    pub dir: PathBuf,
    pub name: Option<String>,
    pub scripts: Vec<Script>,
}

/// Discover the root package and its declared workspace members without spawning.
pub fn discover_scripts(project_root: &Path) -> Vec<Package> {
    let Ok(root) = project_root.canonicalize() else {
        return Vec::new();
    };
    let Some((package, workspaces)) = with_manifest(&root, |manifest| {
        Some((read_package(&root, manifest)?, workspace_patterns(manifest)))
    }) else {
        return Vec::new();
    };

    let mut packages = vec![package];
    let mut seen = HashSet::from([root.clone()]);
    for pattern in workspaces {
        for dir in workspace_members(&root, &pattern) {
            if seen.insert(dir.clone())
                && let Some(package) = with_manifest(&dir, |manifest| read_package(&dir, manifest))
            {
                packages.push(package);
            }
        }
    }
    packages
}

pub(crate) fn with_manifest<T>(
    dir: &Path,
    read: impl FnOnce(&Value<'_>) -> Option<T>,
) -> Option<T> {
    let path = dir.join("package.json");
    let metadata = path.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > MANIFEST_BYTES {
        return None;
    }
    let mut source = String::new();
    File::open(path)
        .ok()?
        .take(MANIFEST_BYTES + 1)
        .read_to_string(&mut source)
        .ok()?;
    if source.len() as u64 > MANIFEST_BYTES || !strict_json_syntax(&source) {
        return None;
    }
    let manifest = jsonc::parse("package.json", &source).ok()?;
    read(&manifest)
}

// The shared parser validates JSON grammar with comments and trailing commas
// enabled for project settings. Reject those extensions in package manifests.
fn strict_json_syntax(source: &str) -> bool {
    let mut quoted = false;
    let mut trailing_comma = false;
    let mut bytes = source.trim_start_matches('\u{feff}').bytes();
    while let Some(byte) = bytes.next() {
        if quoted {
            match byte {
                b'"' => quoted = false,
                b'\\' => {
                    bytes.next();
                }
                0..=0x1f => return false,
                _ => {}
            }
        } else {
            match byte {
                b' ' | b'\t' | b'\r' | b'\n' => continue,
                b'/' | 0..=0x1f | 0x80..=0xff => return false,
                b']' | b'}' if trailing_comma => return false,
                _ => {}
            }
            quoted = byte == b'"';
            trailing_comma = byte == b',';
        }
    }
    true
}

pub(crate) fn read_package(dir: &Path, manifest: &Value<'_>) -> Option<Package> {
    let object = manifest.as_object()?;
    let scripts = object
        .get_object("scripts")
        .into_iter()
        .flat_map(|scripts| &scripts.properties)
        .filter_map(|property| {
            Some(Script {
                name: property.name.as_str().to_owned(),
                command: property.value.as_string_lit()?.value.to_string(),
            })
        })
        .collect();
    Some(Package {
        dir: dir.to_owned(),
        name: object.get_string("name").map(|name| name.value.to_string()),
        scripts,
    })
}

fn workspace_patterns(manifest: &Value<'_>) -> Vec<String> {
    let array = manifest
        .as_object()
        .and_then(|object| object.get("workspaces"))
        .and_then(|property| {
            property.value.as_array().or_else(|| {
                property
                    .value
                    .as_object()
                    .and_then(|object| object.get_array("packages"))
            })
        });
    array
        .into_iter()
        .flat_map(|array| &array.elements)
        .filter_map(|value| {
            value
                .as_string_lit()
                .map(|literal| literal.value.to_string())
        })
        .collect()
}

fn workspace_members(root: &Path, pattern: &str) -> Vec<PathBuf> {
    let wildcard = pattern.strip_suffix("/*");
    let path = wildcard.unwrap_or(pattern);
    if path.is_empty()
        || Path::new(path).is_absolute()
        || path.starts_with('!')
        || path.contains(['*', '?', '[', ']', '{', '}'])
    {
        return Vec::new();
    }
    let Some(dir) = contained_directory(root, &root.join(path)) else {
        return Vec::new();
    };
    if wildcard.is_none() {
        return vec![dir];
    }

    let mut paths: Vec<_> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect();
    paths.sort_unstable();
    paths
        .into_iter()
        .filter_map(|path| contained_directory(root, &path))
        .collect()
}

fn contained_directory(root: &Path, path: &Path) -> Option<PathBuf> {
    let dir = path.canonicalize().ok()?;
    (dir.starts_with(root) && dir.is_dir()).then_some(dir)
}

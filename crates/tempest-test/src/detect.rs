use std::{
    collections::HashMap,
    ffi::OsStr,
    fmt,
    fs::{self, File},
    io::{self, Read},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Mutex,
    time::SystemTime,
};

use serde_json::Value;
use tempest_project::{read_bounded, resolve_path};
use tree_sitter::{Node, Parser, Tree};

use crate::discover::string_name;

pub const PLAYWRIGHT_CONFIG_EXTENSIONS: &[&str] = &["ts", "js", "mjs", "mts", "cjs", "cts"];

const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
const MAX_CONFIG_BYTES: u64 = 1024 * 1024;
const PRECEDENCE: &[RunnerKind] = &[
    RunnerKind::Vitest,
    RunnerKind::Jest,
    RunnerKind::Karma,
    RunnerKind::Mocha,
    RunnerKind::Playwright,
    RunnerKind::Cypress,
    RunnerKind::Cargo,
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RunnerKind {
    Jest,
    Vitest,
    Karma,
    Mocha,
    Playwright,
    Cypress,
    Pytest,
    Cargo,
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
            Self::Pytest => "pytest",
            Self::Cargo => "cargo",
        }
    }

    pub fn package(self) -> &'static str {
        match self {
            Self::Playwright => "@playwright/test",
            Self::Pytest => "pytest",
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
    Ok(preferred_runner(&root, &package_dir, |_| true))
}

/// Find the nearest in-project Cargo manifest for a Rust file without running Cargo.
pub fn detect_cargo(
    project_root: &Path,
    file: &Path,
    path_env: &OsStr,
) -> Result<Option<Runner>, DetectError> {
    if file.extension() != Some(OsStr::new("rs")) {
        return Ok(None);
    }
    let root = project_root.canonicalize().map_err(DetectError::Io)?;
    let file = resolve_path(file).map_err(DetectError::Io)?;
    if !file.starts_with(&root) {
        return Err(DetectError::OutsideProject);
    }
    let Some(directory) = file.parent() else {
        return Ok(None);
    };
    for package_dir in ancestry(&root, directory) {
        let manifest = package_dir.join("Cargo.toml");
        if !manifest.is_file() {
            continue;
        }
        let manifest = manifest.canonicalize().map_err(DetectError::Io)?;
        if !manifest.starts_with(&root) {
            return Err(DetectError::OutsideProject);
        }
        return Ok(Some(Runner {
            kind: RunnerKind::Cargo,
            package_dir: package_dir.to_owned(),
            bin: tempest_process::find_executable_in(OsStr::new("cargo"), path_env, package_dir),
        }));
    }
    Ok(None)
}

fn preferred_runner(
    root: &Path,
    package_dir: &Path,
    accepts: impl Fn(RunnerKind) -> bool,
) -> Option<Runner> {
    let dirs = ancestry(root, package_dir);
    let find_bin = |kind: RunnerKind| dirs.clone().find_map(|dir| binary(dir, kind.name()));
    let resolved = match dirs
        .clone()
        .flat_map(declaration)
        .find(|&kind| accepts(kind))
    {
        Some(kind) => Some((kind, find_bin(kind))),
        None => PRECEDENCE
            .iter()
            .copied()
            .filter(|&kind| kind != RunnerKind::Cargo)
            .filter(|&kind| accepts(kind))
            .find_map(|kind| find_bin(kind).map(|bin| (kind, Some(bin)))),
    };
    resolved.map(|(kind, bin)| Runner {
        kind,
        package_dir: package_dir.to_owned(),
        bin,
    })
}

/// List each declared or installed runner within the project, in precedence order.
pub fn detect_all(project_root: &Path, package_dir: &Path) -> Result<Vec<Runner>, DetectError> {
    let (root, package_dir) = canonical_package(project_root, package_dir)?;
    Ok(package_runners(&root, &package_dir))
}

fn package_runners(root: &Path, package_dir: &Path) -> Vec<Runner> {
    let dirs = ancestry(root, package_dir);
    let declared: Vec<_> = dirs.clone().flat_map(declaration).collect();
    PRECEDENCE
        .iter()
        .copied()
        .filter(|&kind| kind != RunnerKind::Cargo)
        .filter_map(|kind| {
            let bin = dirs.clone().find_map(|dir| binary(dir, kind.name()));
            (bin.is_some() || declared.contains(&kind)).then(|| Runner {
                kind,
                bin,
                package_dir: package_dir.to_owned(),
            })
        })
        .collect()
}

#[derive(Default)]
pub struct ConfigCache {
    test_dirs: Mutex<HashMap<PathBuf, CachedTestDir>>,
}

struct CachedTestDir {
    modified: SystemTime,
    dir: Option<PathBuf>,
}

/// Choose the runner for one source file without loading project code.
pub fn runner_for_file(
    project_root: &Path,
    package_dir: &Path,
    file: &Path,
    source: &str,
    cache: &ConfigCache,
) -> Result<Option<Runner>, DetectError> {
    let (root, package_dir) = canonical_package(project_root, package_dir)?;
    let file = resolve_path(file).map_err(DetectError::Io)?;
    if !file.starts_with(&root) {
        return Err(DetectError::OutsideProject);
    }
    let runners = package_runners(&root, &package_dir);
    if runners.len() <= 1 {
        return Ok(runners.into_iter().next());
    }
    let Some(playwright) = runners
        .iter()
        .find(|runner| runner.kind == RunnerKind::Playwright)
    else {
        return detect(&root, &package_dir);
    };
    if imports_playwright(&file, source)
        || cache
            .playwright_test_dir(&root, &package_dir)
            .is_some_and(|dir| file.starts_with(dir))
    {
        Ok(Some(playwright.clone()))
    } else {
        Ok(preferred_runner(&root, &package_dir, |kind| {
            kind != RunnerKind::Playwright
        }))
    }
}

impl ConfigCache {
    fn playwright_test_dir(&self, root: &Path, package: &Path) -> Option<PathBuf> {
        let config = PLAYWRIGHT_CONFIG_EXTENSIONS
            .iter()
            .map(|ext| package.join(format!("playwright.config.{ext}")))
            .find(|path| path.is_file())?;
        let canonical = config.canonicalize().ok()?;
        if !canonical.starts_with(root) {
            return None;
        }
        let mut cache = self.test_dirs.lock().unwrap();
        let modified = canonical.metadata().ok()?.modified().ok()?;
        let entry = cache
            .entry(config.clone())
            .or_insert_with(|| CachedTestDir {
                modified,
                dir: read_playwright_test_dir(&config, &canonical),
            });
        if entry.modified != modified {
            entry.modified = modified;
            entry.dir = read_playwright_test_dir(&config, &canonical);
        }
        let dir = package.join(entry.dir.as_ref()?);
        drop(cache);
        resolve_path(&dir).ok()
    }
}

fn parse_javascript(path: &Path, source: &str) -> Option<Tree> {
    let grammar = &tempest_syntax::language_for_path(path)?.grammar;
    let mut parser = Parser::new();
    parser.set_language(grammar).ok()?;
    parser.parse(source, None)
}

fn imports_playwright(path: &Path, source: &str) -> bool {
    parse_javascript(path, source)
        .is_some_and(|tree| has_playwright_import(tree.root_node(), source))
}

fn has_playwright_import(node: Node<'_>, source: &str) -> bool {
    let specifier = match node.kind() {
        "import_statement" | "import_require_clause" => node.child_by_field_name("source"),
        "call_expression"
            if node
                .child_by_field_name("function")
                .is_some_and(|function| {
                    function.kind() == "import"
                        || (function.kind() == "identifier"
                            && source.get(function.byte_range()) == Some("require"))
                }) =>
        {
            node.child_by_field_name("arguments").and_then(|args| {
                args.named_children(&mut args.walk())
                    .find(|arg| !arg.is_extra())
            })
        }
        _ => None,
    };
    specifier
        .and_then(|node| string_name(node, source))
        .as_deref()
        == Some(RunnerKind::Playwright.package())
        || node
            .named_children(&mut node.walk())
            .any(|child| has_playwright_import(child, source))
}

fn read_playwright_test_dir(config: &Path, canonical: &Path) -> Option<PathBuf> {
    let source = String::from_utf8(read_bounded(canonical, MAX_CONFIG_BYTES).ok()?).ok()?;
    let tree = parse_javascript(config, &source)?;
    let root = tree.root_node();
    if root.has_error() {
        return None;
    }
    let mut object = root
        .named_children(&mut root.walk())
        .filter_map(|node| config_export(node, &source))
        .last()?;
    if object.kind() == "call_expression" {
        let function = object.child_by_field_name("function")?;
        if source.get(function.byte_range())? != "defineConfig" {
            return None;
        }
        let args = object.child_by_field_name("arguments")?;
        object = args
            .named_children(&mut args.walk())
            .find(|node| !node.is_extra())?;
    }
    if object.kind() != "object" {
        return None;
    }
    let value = object
        .named_children(&mut object.walk())
        .filter_map(|pair| {
            let key = pair.child_by_field_name("key")?;
            let key_text = source.get(key.byte_range())?;
            if key_text == "testDir" || string_name(key, &source).as_deref() == Some("testDir") {
                pair.child_by_field_name("value")
            } else {
                None
            }
        })
        .last()?;
    (value.kind() == "string")
        .then(|| string_name(value, &source).map(PathBuf::from))
        .flatten()
}

fn config_export<'a>(node: Node<'a>, source: &str) -> Option<Node<'a>> {
    if node.kind() == "export_statement" {
        return node.child_by_field_name("value");
    }
    if node.kind() != "expression_statement" {
        return None;
    }
    let assignment = node.named_child(0)?;
    let left = assignment.child_by_field_name("left")?;
    (assignment.kind() == "assignment_expression"
        && source.get(left.byte_range())? == "module.exports")
        .then(|| assignment.child_by_field_name("right"))
        .flatten()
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
        .filter(|&kind| kind != RunnerKind::Cargo)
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

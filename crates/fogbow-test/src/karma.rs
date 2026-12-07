use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
};

use fogbow_process::Spec;
use fogbow_project::read_bounded;

use crate::{
    FileReport, NodeKind, RunnerKind, Scope, Status, TestEvent, TestNode, detect::ancestry,
    list_tests_for, name_filter,
};

pub(crate) const CONFIG_ENV: &str = "FOGBOW_KARMA_CONFIG";
pub(crate) const GREP_ENV: &str = "FOGBOW_KARMA_GREP";
pub(crate) const FILE_ENV: &str = "FOGBOW_KARMA_FILE";
const COVERAGE_ENV: &str = "FOGBOW_KARMA_COVERAGE";
const LEGACY_COVERAGE_ENV: &str = "TEMPEST_KARMA_COVERAGE";
pub(crate) const CONFIG_SOURCE: &str = include_str!("reporter/karma.conf.cjs");
const MAX_SOURCE_BYTES: u64 = 1024 * 1024;

pub(crate) fn configure_coverage(spec: &mut Spec, coverage: Option<&Path>) {
    for key in [COVERAGE_ENV, LEGACY_COVERAGE_ENV] {
        if let Some(directory) = coverage {
            spec.env
                .push((key.into(), directory.as_os_str().to_owned()));
        } else {
            spec.env_remove.push(key.into());
        }
    }
}

#[cfg(test)]
#[path = "legacy_karma_env_tests.rs"]
mod legacy_karma_env_tests;

pub(crate) fn config_path(package: &Path) -> Option<PathBuf> {
    [
        "karma.conf.js",
        "karma.conf.cjs",
        ".config/karma.conf.js",
        ".config/karma.conf.cjs",
    ]
    .into_iter()
    .map(|name| package.join(name))
    .find(|path| path.is_file())
}

pub(crate) fn has_coverage(root: &Path, package: &Path) -> bool {
    ancestry(root, package).any(|dir| dir.join("node_modules/karma-coverage").is_dir())
}

pub(crate) fn grep(scope: &Scope) -> Option<String> {
    let mut chains = Vec::new();
    match scope {
        Scope::All | Scope::PlaywrightFailed(_) => return None,
        Scope::Test { names, .. } => chains.push(names.clone()),
        Scope::File(file) => chains.extend(file_selection(file)?),
        Scope::Failed(tests) => {
            for (file, names) in tests {
                if names.is_empty() {
                    chains.extend(file_selection(file)?);
                } else {
                    chains.push(names.clone());
                }
            }
        }
    }
    Some(name_filter(RunnerKind::Karma, &chains))
}

fn file_selection(file: &Path) -> Option<Vec<Vec<String>>> {
    let source = read_source(file)?;
    // The config is evaluated in Karma. Before that, consider both dialects
    // for the grep and use the actual framework for attribution.
    let mut listing = Listing::default();
    for kind in [RunnerKind::Karma, RunnerKind::Mocha] {
        listing.collect(&list_tests_for(kind, file, &source), &mut Vec::new());
    }
    (!listing.dynamic && !listing.chains.is_empty()).then_some(listing.chains)
}

fn read_source(file: &Path) -> Option<String> {
    String::from_utf8(read_bounded(file, MAX_SOURCE_BYTES).ok()?).ok()
}

#[derive(Default)]
struct Listing {
    chains: Vec<Vec<String>>,
    dynamic: bool,
}

impl Listing {
    fn collect(&mut self, nodes: &[TestNode], parent: &mut Vec<String>) {
        for node in nodes {
            if node.dynamic {
                self.dynamic = true;
                continue;
            }
            let Some(name) = &node.name else { continue };
            parent.push(name.clone());
            match node.kind {
                NodeKind::Suite => self.collect(&node.children, parent),
                NodeKind::Test => self.chains.push(parent.clone()),
            }
            parent.pop();
        }
    }
}

pub(crate) struct Index {
    root: PathBuf,
    config: PathBuf,
    scoped_file: Option<PathBuf>,
    scoped_dynamic: bool,
    files: HashMap<Vec<String>, BTreeSet<PathBuf>>,
}

impl Index {
    pub(crate) fn new(root: PathBuf, config: PathBuf, scoped_file: Option<PathBuf>) -> Self {
        Self {
            root,
            config,
            scoped_file,
            scoped_dynamic: false,
            files: HashMap::new(),
        }
    }

    pub(crate) fn update(&mut self, paths: Vec<PathBuf>, frameworks: &[String]) {
        let has = |name| frameworks.iter().any(|framework| framework == name);
        let kind = if has("mocha") && !has("jasmine") {
            RunnerKind::Mocha
        } else {
            RunnerKind::Karma
        };
        self.files.clear();
        self.scoped_dynamic = false;
        for path in paths {
            if !is_project_source(&self.root, &path) {
                continue;
            }
            let Ok(path) = path.canonicalize() else {
                continue;
            };
            if !is_project_source(&self.root, &path) {
                continue;
            }
            let Some(source) = read_source(&path) else {
                continue;
            };
            let mut listing = Listing::default();
            listing.collect(&list_tests_for(kind, &path, &source), &mut Vec::new());
            self.scoped_dynamic |= listing.dynamic && self.scoped_file.as_ref() == Some(&path);
            for chain in listing.chains {
                self.files.entry(chain).or_default().insert(path.clone());
            }
        }
    }

    pub(crate) fn file_for(&self, names: &[String]) -> PathBuf {
        let candidate = match self.files.get(names) {
            Some(files) if files.len() == 1 => files.first(),
            Some(files) => self
                .scoped_file
                .as_ref()
                .filter(|path| files.contains(*path)),
            None if self.scoped_dynamic => self.scoped_file.as_ref(),
            None => None,
        };
        candidate.unwrap_or(&self.config).clone()
    }
}

fn is_project_source(root: &Path, path: &Path) -> bool {
    path.strip_prefix(root).is_ok_and(|relative| {
        !relative
            .components()
            .any(|part| part.as_os_str() == "node_modules")
    })
}

pub(crate) struct Results<'a> {
    pub(crate) root: &'a Path,
    pub(crate) config: &'a Path,
    pub(crate) scope: &'a Scope,
    files: BTreeMap<PathBuf, FileReport>,
    saw_results: bool,
}

impl<'a> Results<'a> {
    pub(crate) fn new(root: &'a Path, config: &'a Path, scope: &'a Scope) -> Self {
        Self {
            root,
            config,
            scope,
            files: BTreeMap::new(),
            saw_results: false,
        }
    }

    pub(crate) fn record(&mut self, event: &TestEvent) -> bool {
        match event {
            TestEvent::Finished { file, test } => {
                self.saw_results = true;
                if !self.includes(file, Some(&test.names)) {
                    return false;
                }
                let report = self.file(file);
                report.failed |= test.status == Status::Failed;
                report.tests.push(test.clone());
                true
            }
            TestEvent::FileFinished {
                file,
                failed,
                message,
            } => {
                if self.includes(file, None) {
                    let report = self.file(file);
                    report.failed |= failed;
                    report.message.clone_from(message);
                }
                false // Emit each file's final state once, at exit.
            }
            TestEvent::Output { .. } => true,
            _ => false,
        }
    }

    pub(crate) fn take_files(&mut self) -> Vec<FileReport> {
        std::mem::take(&mut self.files).into_values().collect()
    }

    pub(crate) fn discarded_every_result(&self) -> bool {
        self.saw_results
            && !matches!(self.scope, Scope::All)
            && self.files.values().all(|file| file.tests.is_empty())
    }

    fn file(&mut self, path: &Path) -> &mut FileReport {
        self.files
            .entry(path.to_owned())
            .or_insert_with(|| FileReport {
                path: path.to_owned(),
                failed: false,
                message: None,
                tests: Vec::new(),
            })
    }

    fn includes(&self, file: &Path, chain: Option<&[String]>) -> bool {
        match self.scope {
            Scope::All => true,
            Scope::PlaywrightFailed(_) => false,
            Scope::File(path) => path == file,
            Scope::Test { file: path, names } => {
                path == file && chain.is_none_or(|chain| names == chain)
            }
            Scope::Failed(tests) => tests.iter().any(|(path, names)| {
                path == file && (names.is_empty() || chain.is_none_or(|chain| names == chain))
            }),
        }
    }
}

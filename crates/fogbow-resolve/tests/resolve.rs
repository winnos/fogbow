use std::{
    fs,
    path::{Path, PathBuf},
};

use fogbow_project::TrustStore;
use fogbow_resolve::{Resolution, ResolveError, ResolveRequest, resolve};

#[path = "resolve/bundler_trust.rs"]
mod bundler_trust;
#[path = "resolve/probe.rs"]
mod probe;
#[path = "resolve/trust.rs"]
mod trust;
#[path = "resolve/tsconfig.rs"]
mod tsconfig;
#[path = "resolve/vite.rs"]
mod vite;
#[path = "resolve/webpack.rs"]
mod webpack;

struct Project {
    _directory: tempfile::TempDir,
    root: PathBuf,
    importer: PathBuf,
    trust: TrustStore,
}

impl Project {
    fn untrusted() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("project");
        let importer = write(&root.join("src/main.ts"), "");
        let trust = TrustStore::load(directory.path().join("trust"));
        Self {
            _directory: directory,
            root: root.canonicalize().unwrap(),
            importer,
            trust,
        }
    }

    fn trusted() -> Self {
        let mut project = Self::untrusted();
        project.trust.trust(&project.root).unwrap();
        project
    }

    fn file(&self, path: &str, source: &str) -> PathBuf {
        write(&self.root.join(path), source)
    }

    fn resolve(&self, specifier: &str) -> Result<Resolution, ResolveError> {
        resolve(
            &ResolveRequest {
                project_root: &self.root,
                importer: &self.importer,
                specifier,
            },
            &self.trust,
        )
    }
}

fn write(path: &Path, source: &str) -> PathBuf {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, source).unwrap();
    path.canonicalize().unwrap()
}

fn assert_not_found(result: Result<Resolution, ResolveError>) {
    assert!(
        matches!(&result, Err(ResolveError::NotFound { unsupported }) if unsupported.is_empty()),
        "{result:?}"
    );
}

#[path = "resolve/enumerate.rs"]
mod enumerate;
#[path = "resolve/manual.rs"]
mod manual;
#[path = "resolve/table.rs"]
mod table;

#[path = "resolve/reverse.rs"]
mod reverse;

#[path = "resolve/legacy_config.rs"]
mod legacy_config;

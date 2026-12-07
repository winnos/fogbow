use std::{
    fs,
    path::{Path, PathBuf},
};

use fogbow_frameworks::{Framework, Frameworks, FrameworksError, Resolved, Source};
use tempfile::TempDir;

#[path = "frameworks/config.rs"]
mod config;
#[path = "frameworks/detect.rs"]
mod detect;

struct Project {
    _temp: TempDir,
    root: PathBuf,
}

impl Project {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap().join("project");
        fs::create_dir(&root).unwrap();
        Self { _temp: temp, root }
    }

    fn write(&self, relative: &str, contents: &str) -> PathBuf {
        let path = self.root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, contents).unwrap();
        path
    }

    fn auto(&self) -> Frameworks {
        Frameworks::auto(&self.root).unwrap()
    }

    fn resolve(&self, path: &str) -> Option<Resolved> {
        self.auto().resolve(&self.root.join(path)).unwrap()
    }

    fn parent(&self) -> &Path {
        self.root.parent().unwrap()
    }
}

#[path = "frameworks/legacy_config.rs"]
mod legacy_config;

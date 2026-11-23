use std::{fs, path::PathBuf};
use tempest_history::{HistoryStore, Retention};

pub struct Sandbox {
    _directory: tempfile::TempDir,
    pub app_support: PathBuf,
    pub project: PathBuf,
}

impl Sandbox {
    pub fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let app_support = directory.path().join("app-support");
        let project = directory.path().join("project");
        fs::create_dir(&project).unwrap();
        Self {
            _directory: directory,
            app_support,
            project,
        }
    }

    pub fn open(&self, retention: Retention) -> HistoryStore {
        HistoryStore::open(&self.app_support, retention).unwrap()
    }

    pub fn indexes(&self) -> Vec<PathBuf> {
        children(self.app_support.join("local-history/v1/files"))
    }

    pub fn objects(&self) -> Vec<PathBuf> {
        children(self.app_support.join("local-history/v1/objects"))
            .into_iter()
            .flat_map(children)
            .collect()
    }
}

fn children(directory: PathBuf) -> Vec<PathBuf> {
    fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect()
}

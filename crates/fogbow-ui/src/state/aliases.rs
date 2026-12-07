use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use fogbow_project::{ChangeKind, ProjectChange, TrustStore};
use fogbow_resolve::{AliasTable, ResolveError, load_table};

#[derive(Clone, Default)]
pub(crate) struct AliasCache(Arc<Mutex<Tables>>);

#[derive(Default)]
struct Tables {
    epoch: u64,
    directories: HashMap<(PathBuf, PathBuf), Arc<AliasTable>>,
}

impl AliasCache {
    pub fn table(
        &self,
        root: &Path,
        directory: &Path,
        trust: &TrustStore,
    ) -> Result<Arc<AliasTable>, ResolveError> {
        if !trust.is_trusted(root) {
            return Err(ResolveError::Untrusted);
        }
        let key = (root.to_owned(), directory.to_owned());
        let (epoch, cached) = {
            let tables = self.0.lock().unwrap();
            (tables.epoch, tables.directories.get(&key).cloned())
        };
        if let Some(cached) = cached.filter(|table| table.is_current()) {
            return Ok(cached);
        }
        let loaded = Arc::new(load_table(root, directory, trust)?);
        let mut tables = self.0.lock().unwrap();
        if tables.epoch == epoch {
            tables.directories.insert(key, loaded.clone());
        }
        Ok(loaded)
    }

    pub fn clear(&self) {
        let mut tables = self.0.lock().unwrap();
        tables.epoch = tables.epoch.wrapping_add(1);
        tables.directories.clear();
    }

    pub fn changed(&self, root: &Path, changes: &[ProjectChange]) {
        let mut tables = self.0.lock().unwrap();
        if changes.iter().any(|change| {
            let path = &change.path;
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default();
            let absolute = root.join(path);
            fogbow_project::legacy::is_config_path(path, ".fogbow/resolve.json")
                || name == "jsconfig.json"
                || name.starts_with("tsconfig") && name.ends_with(".json")
                || name.starts_with("vite.config.")
                || name.starts_with("webpack.config.")
                || tables.directories.values().any(|table| {
                    table.inputs.iter().any(|input| {
                        input.path == absolute
                            || change.kind == ChangeKind::Removed
                                && input.path.starts_with(&absolute)
                    })
                })
        }) {
            tables.epoch = tables.epoch.wrapping_add(1);
            tables.directories.clear();
        }
    }
}

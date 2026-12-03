use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};
use tempest_frameworks::{Framework, Frameworks};

#[derive(Default)]
pub(crate) struct Detection {
    by_path: HashMap<PathBuf, Option<Framework>>,
}

impl Detection {
    pub(crate) fn angular(&self, path: &Path) -> bool {
        self.by_path.get(path) == Some(&Some(Framework::Angular))
    }

    pub(crate) fn needs_classification(&self, path: &Path) -> bool {
        matches!(
            path.extension().and_then(|ext| ext.to_str()),
            Some("ts" | "html")
        ) && !self.by_path.contains_key(path)
    }

    pub(crate) fn classify(root: &Path, paths: Vec<PathBuf>) -> Self {
        let frameworks = Frameworks::load(root).ok();
        let by_path = paths
            .into_iter()
            .map(|path| {
                let framework = frameworks.as_ref().and_then(|frameworks| {
                    frameworks
                        .resolve(&path)
                        .ok()
                        .flatten()
                        .map(|resolved| resolved.framework)
                });
                (path, framework)
            })
            .collect();
        Self { by_path }
    }

    pub(crate) fn extend(&mut self, detection: Self) {
        self.by_path.extend(detection.by_path);
    }
}

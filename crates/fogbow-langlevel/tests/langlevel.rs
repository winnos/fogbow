use std::{fs, path::PathBuf};

use fogbow_langlevel::{CONFIG_PATH, LangLevelError, LanguageLevels, Level, Resolution, Source};

#[path = "langlevel/config.rs"]
mod config;
#[path = "langlevel/jsx.rs"]
mod jsx;
#[path = "langlevel/resolve.rs"]
mod resolve;
#[path = "langlevel/write.rs"]
mod write;

struct Project {
    _temp: tempfile::TempDir,
    root: PathBuf,
}

impl Project {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap().join("project");
        fs::create_dir(&root).unwrap();
        Self { _temp: temp, root }
    }

    fn write_config(&self, contents: impl AsRef<[u8]>) -> PathBuf {
        let path = self.root.join(".fogbow/language-level.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, contents).unwrap();
        path
    }

    fn load(&self) -> LanguageLevels {
        LanguageLevels::load(&self.root).unwrap()
    }

    fn resolve(&self, file: &str) -> Resolution {
        self.load().resolve(&self.root.join(file)).unwrap()
    }
}

#[path = "langlevel/legacy_config.rs"]
mod legacy_config;

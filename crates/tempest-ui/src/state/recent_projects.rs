use std::{
    fs, io,
    path::{Path, PathBuf},
};

const FILE: &str = "recent-projects.json";
const LIMIT: usize = 50;
pub const MENU_LIMIT: usize = 10;

pub fn menu_paths(paths: &[PathBuf]) -> &[PathBuf] {
    &paths[..paths.len().min(MENU_LIMIT)]
}

pub(crate) struct Store {
    pub directory: PathBuf,
    paths: Vec<PathBuf>,
}

impl Store {
    pub fn load(directory: PathBuf) -> Self {
        let entries = fs::read(directory.join(FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Vec<PathBuf>>(&bytes).ok())
            .unwrap_or_default();
        let mut paths = Vec::new();
        for path in entries.into_iter().filter(|path| path.is_absolute()) {
            if !paths.contains(&path) {
                paths.push(path);
            }
            if paths.len() == LIMIT {
                break;
            }
        }
        Self { directory, paths }
    }

    pub fn paths(&self) -> &[PathBuf] {
        &self.paths
    }

    /// The launch and switch paths supply the canonical project root.
    pub fn record(&mut self, path: &Path) -> io::Result<()> {
        if self.paths.first().is_some_and(|first| first == path) {
            return Ok(());
        }
        let previous = self.paths.clone();
        self.paths.retain(|entry| entry != path);
        self.paths.insert(0, path.to_owned());
        self.paths.truncate(LIMIT);
        if let Err(error) = self.persist() {
            self.paths = previous;
            return Err(error);
        }
        Ok(())
    }

    pub fn remove(&mut self, path: &Path) -> io::Result<()> {
        let before = self.paths.len();
        self.paths.retain(|entry| entry != path);
        if self.paths.len() != before {
            self.persist()?;
        }
        Ok(())
    }

    fn persist(&self) -> io::Result<()> {
        fs::create_dir_all(&self.directory)?;
        let mut bytes = serde_json::to_vec_pretty(&self.paths)?;
        bytes.push(b'\n');
        tempest_project::atomic::write(&self.directory.join(FILE), &bytes)
    }
}

pub fn label(path: &Path) -> String {
    label_with_home(path, std::env::home_dir().as_deref())
}

fn label_with_home(path: &Path, home: Option<&Path>) -> String {
    let (name, parent) = parts(path, home);
    match parent {
        Some(parent) => format!("{name} — {parent}"),
        None => name,
    }
}

pub(crate) fn parts(path: &Path, home: Option<&Path>) -> (String, Option<String>) {
    let name = path
        .file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned();
    let parent = path.parent().map(|parent| {
        let relative = home.and_then(|home| parent.strip_prefix(home).ok());
        match relative {
            Some(relative) if relative.as_os_str().is_empty() => "~".into(),
            Some(relative) => format!("~/{}", relative.display()),
            None => parent.display().to_string(),
        }
    });
    (name, parent)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recording_moves_a_folder_to_the_front_without_duplicates() {
        let directory = tempfile::tempdir().unwrap();
        let mut store = Store::load(directory.path().into());
        for path in ["/a", "/b", "/a"] {
            store.record(Path::new(path)).unwrap();
        }
        assert_eq!(store.paths(), [Path::new("/a"), Path::new("/b")]);
    }

    #[test]
    fn recording_the_first_project_leaves_the_persisted_file_alone() {
        let directory = tempfile::tempdir().unwrap();
        let mut store = Store::load(directory.path().into());
        let project = directory.path().join("project");
        store.record(&project).unwrap();
        let persisted = directory.path().join(FILE);
        let original = fs::File::open(&persisted).unwrap();
        use std::os::unix::fs::MetadataExt;
        store.record(&project).unwrap();
        assert_eq!(
            fs::metadata(persisted).unwrap().ino(),
            original.metadata().unwrap().ino()
        );
    }

    #[test]
    fn the_list_is_capped_at_fifty_and_persists_most_recent_first() {
        let directory = tempfile::tempdir().unwrap();
        let mut store = Store::load(directory.path().into());
        for i in 0..52 {
            store.record(Path::new(&format!("/folder-{i}"))).unwrap();
        }
        let expected: Vec<_> = (2..52)
            .rev()
            .map(|i| PathBuf::from(format!("/folder-{i}")))
            .collect();
        assert_eq!(store.paths(), expected);
        assert_eq!(Store::load(directory.path().into()).paths(), expected);
    }

    #[test]
    fn the_menu_slice_is_the_ten_newest() {
        let directory = tempfile::tempdir().unwrap();
        let mut store = Store::load(directory.path().into());
        assert!(menu_paths(store.paths()).is_empty());
        for i in 0..15 {
            store.record(Path::new(&format!("/folder-{i}"))).unwrap();
        }
        let expected: Vec<_> = (5..15)
            .rev()
            .map(|i| PathBuf::from(format!("/folder-{i}")))
            .collect();
        assert_eq!(menu_paths(store.paths()), expected);
        assert_eq!(store.paths().len(), 15);
    }

    #[test]
    fn a_corrupt_or_missing_file_loads_as_empty() {
        let directory = tempfile::tempdir().unwrap();
        assert!(Store::load(directory.path().into()).paths().is_empty());
        fs::write(directory.path().join(FILE), b"not json").unwrap();
        assert!(Store::load(directory.path().into()).paths().is_empty());
    }

    #[test]
    fn an_oversized_file_with_duplicates_loads_capped_and_unique() {
        let directory = tempfile::tempdir().unwrap();
        let mut entries = vec![PathBuf::from("/folder-0")];
        entries.extend((0..52).map(|i| PathBuf::from(format!("/folder-{i}"))));
        fs::write(
            directory.path().join(FILE),
            serde_json::to_vec(&entries).unwrap(),
        )
        .unwrap();
        let expected: Vec<_> = (0..50)
            .map(|i| PathBuf::from(format!("/folder-{i}")))
            .collect();
        assert_eq!(Store::load(directory.path().into()).paths(), expected);
    }

    #[test]
    fn relative_entries_are_dropped_on_load() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(directory.path().join(FILE), br#"["relative", "/absolute"]"#).unwrap();
        assert_eq!(
            Store::load(directory.path().into()).paths(),
            [Path::new("/absolute")]
        );
    }

    #[test]
    fn labels_show_the_name_and_the_home_relative_parent() {
        let home = Some(Path::new("/Users/test"));
        assert_eq!(
            label_with_home(Path::new("/Users/test/code/app"), home),
            "app — ~/code"
        );
        assert_eq!(
            label_with_home(Path::new("/Users/test/app"), home),
            "app — ~"
        );
        assert_eq!(
            label_with_home(Path::new("/opt/code/app"), home),
            "app — /opt/code"
        );
        assert_eq!(label_with_home(Path::new("/"), home), "/");
    }
}

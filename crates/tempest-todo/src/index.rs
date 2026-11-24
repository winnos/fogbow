use crate::{Patterns, TodoItem, language::Language, scan};
use std::{
    collections::{BTreeMap, HashMap},
    fs::{self, File},
    io::{self, Read},
    path::{Component, Path, PathBuf},
};
use tempest_project::{ChangeKind, ProjectEvent, index_files};

const MAX_BYTES: u64 = 1024 * 1024;
type FileItems = BTreeMap<PathBuf, Vec<TodoItem>>;

pub struct TodoIndex {
    root: PathBuf,
    patterns: Patterns,
    files: FileItems,
}

impl TodoIndex {
    pub fn scan(root: &Path, patterns: Patterns) -> io::Result<Self> {
        let files = scan_project(root, &patterns)?;
        Ok(Self {
            root: root.canonicalize()?,
            patterns,
            files,
        })
    }

    /// Applies a watcher event. Change batches already carry project-relative, filtered paths.
    pub fn apply(&mut self, event: &ProjectEvent) -> io::Result<()> {
        match event {
            ProjectEvent::Rescan => self.files = scan_project(&self.root, &self.patterns)?,
            ProjectEvent::Changes(changes) => {
                let mut updates = Vec::with_capacity(changes.len());
                for change in changes {
                    let items = match change.kind {
                        ChangeKind::Changed => read_file(&self.root, &change.path, &self.patterns)?,
                        ChangeKind::Removed => Vec::new(),
                    };
                    updates.push((&change.path, items));
                }
                for (path, items) in updates {
                    if items.is_empty() {
                        self.files.remove(path);
                    } else {
                        self.files.insert(path.clone(), items);
                    }
                }
            }
        }
        Ok(())
    }

    pub fn items(&self) -> Vec<&TodoItem> {
        self.files.values().flatten().collect()
    }

    pub fn by_file(&self) -> Vec<(&Path, Vec<&TodoItem>)> {
        self.files
            .iter()
            .map(|(path, items)| (path.as_path(), items.iter().collect()))
            .collect()
    }

    pub fn by_pattern(&self) -> Vec<(&str, Vec<&TodoItem>)> {
        let mut groups: HashMap<&str, Vec<&TodoItem>> = HashMap::new();
        for item in self.files.values().flatten() {
            groups.entry(&item.pattern).or_default().push(item);
        }
        self.patterns
            .names()
            .into_iter()
            .filter_map(|name| groups.remove(name).map(|items| (name, items)))
            .collect()
    }
}

fn scan_project(root: &Path, patterns: &Patterns) -> io::Result<FileItems> {
    let mut files = BTreeMap::new();
    for path in index_files(root)? {
        let items = read_file(root, &path, patterns)?;
        if !items.is_empty() {
            files.insert(path, items);
        }
    }
    Ok(files)
}

fn read_file(root: &Path, path: &Path, patterns: &Patterns) -> io::Result<Vec<TodoItem>> {
    let Some(language) = Language::for_path(path) else {
        return Ok(Vec::new());
    };
    let mut absolute = root.to_owned();
    let mut components = path.components().peekable();
    while let Some(component) = components.next() {
        let Component::Normal(name) = component else {
            return Ok(Vec::new());
        };
        absolute.push(name);
        let Some(metadata) = present(fs::symlink_metadata(&absolute))? else {
            return Ok(Vec::new());
        };
        let allowed = if components.peek().is_some() {
            metadata.is_dir()
        } else {
            metadata.is_file() && metadata.len() <= MAX_BYTES
        };
        if !allowed {
            return Ok(Vec::new());
        }
    }

    let Some(file) = present(File::open(absolute))? else {
        return Ok(Vec::new());
    };
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES || bytes.contains(&0) {
        return Ok(Vec::new());
    }
    Ok(std::str::from_utf8(&bytes)
        .map(|source| scan::scan(path, source, language, patterns))
        .unwrap_or_default())
}

fn present<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

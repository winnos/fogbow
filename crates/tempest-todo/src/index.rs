use crate::{Patterns, TodoItem, language::Language, scan};
use std::{
    collections::{BTreeMap, HashMap},
    fs::{self, File},
    io::{self, Read},
    path::{Component, Path, PathBuf},
};
use tempest_project::{ChangeKind, ProjectEvent, index_files};

const MAX_BYTES: u64 = 1024 * 1024;
type FileResults = BTreeMap<PathBuf, io::Result<Vec<TodoItem>>>;

pub struct TodoIndex {
    root: PathBuf,
    patterns: Patterns,
    files: FileResults,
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
                for change in changes {
                    match change.kind {
                        ChangeKind::Changed => {
                            let result = read_file(&self.root, &change.path, &self.patterns);
                            update_file(&mut self.files, &change.path, result);
                        }
                        ChangeKind::Removed => {
                            self.files.remove(&change.path);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// File read failures from the initial scan and subsequent updates.
    /// A successful retry, removal or rescan clears an obsolete failure.
    pub fn unreadable_files(&self) -> impl Iterator<Item = (&Path, &io::Error)> {
        self.files
            .iter()
            .filter_map(|(path, result)| result.as_ref().err().map(|error| (path.as_path(), error)))
    }

    fn file_items(&self) -> impl Iterator<Item = (&Path, &[TodoItem])> {
        self.files.iter().filter_map(|(path, result)| {
            result.as_deref().ok().map(|items| (path.as_path(), items))
        })
    }

    pub fn items(&self) -> Vec<&TodoItem> {
        self.file_items().flat_map(|(_, items)| items).collect()
    }

    pub fn by_file(&self) -> Vec<(&Path, Vec<&TodoItem>)> {
        self.file_items()
            .map(|(path, items)| (path, items.iter().collect()))
            .collect()
    }

    pub fn by_pattern(&self) -> Vec<(&str, Vec<&TodoItem>)> {
        let mut groups: HashMap<&str, Vec<&TodoItem>> = HashMap::new();
        for item in self.file_items().flat_map(|(_, items)| items) {
            groups.entry(&item.pattern).or_default().push(item);
        }
        self.patterns
            .names()
            .into_iter()
            .filter_map(|name| groups.remove(name).map(|items| (name, items)))
            .collect()
    }

    /// Update one successfully written file using its saved text. The caller supplies a
    /// filtered, project-relative path, as for a watcher change batch.
    pub fn apply_saved(&mut self, path: &Path, text: &str) {
        let items = if text.len() as u64 <= MAX_BYTES && !text.as_bytes().contains(&0) {
            crate::scan_text(path, text, &self.patterns).unwrap_or_default()
        } else {
            Vec::new()
        };
        update_file(&mut self.files, path, Ok(items));
    }
}

fn scan_project(root: &Path, patterns: &Patterns) -> io::Result<FileResults> {
    let mut files = BTreeMap::new();
    for path in index_files(root)? {
        update_file(&mut files, &path, read_file(root, &path, patterns));
    }
    Ok(files)
}

fn update_file(files: &mut FileResults, path: &Path, result: io::Result<Vec<TodoItem>>) {
    if result.as_ref().is_ok_and(Vec::is_empty) {
        files.remove(path);
    } else {
        files.insert(path.to_owned(), result);
    }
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

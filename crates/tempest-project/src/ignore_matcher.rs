use ignore::gitignore::Gitignore;
use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Component, Path, PathBuf},
};

/// A snapshot of the ignore rules used by the project walk.
pub struct IgnoreMatcher {
    root: PathBuf,
    include_node_modules: bool,
    rules: HashMap<PathBuf, Gitignore>,
    directories: HashSet<PathBuf>,
}

impl IgnoreMatcher {
    /// Loads each .gitignore in the walked tree once.
    pub fn new(root: &Path, include_node_modules: bool) -> io::Result<Self> {
        if !fs::symlink_metadata(root)?.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "project root must be a directory, not a symlink",
            ));
        }
        let root = root.canonicalize()?;
        let mut matcher = Self {
            root,
            include_node_modules,
            rules: HashMap::new(),
            directories: HashSet::new(),
        };
        let mut directories = vec![PathBuf::new()];
        while let Some(relative) = directories.pop() {
            let directory = matcher.root.join(&relative);
            let entries = match fs::read_dir(&directory) {
                Ok(entries) => entries,
                Err(error) if relative.as_os_str().is_empty() => return Err(error),
                Err(_) => continue,
            };
            let ignore_file = directory.join(".gitignore");
            if ignore_file.is_file() {
                // Keep valid patterns from a partially invalid file, as the walk does.
                let (rules, _) = Gitignore::new(ignore_file);
                if !rules.is_empty() {
                    matcher.rules.insert(relative.clone(), rules);
                }
            }
            for entry in entries.flatten() {
                let child = relative.join(entry.file_name());
                if entry.file_type().is_ok_and(|kind| kind.is_dir())
                    && !matcher.is_ignored(&child, true)
                {
                    matcher.directories.insert(child.clone());
                    directories.push(child);
                }
            }
        }
        Ok(matcher)
    }

    pub(crate) fn contains_directory(&self, relative: &Path) -> bool {
        self.directories.contains(relative)
    }

    /// Whether a project-relative file or directory is excluded by the walk's ignore rules.
    pub fn is_ignored(&self, relative: &Path, is_dir: bool) -> bool {
        self.excludes_name(relative) || self.excludes_by_rules(relative, is_dir)
    }

    pub(crate) fn excludes_by_rules(&self, relative: &Path, is_dir: bool) -> bool {
        let relative = relative.strip_prefix(".").unwrap_or(relative);
        // A leaf negation cannot restore a path beneath a pruned directory.
        relative
            .ancestors()
            .take_while(|path| !path.as_os_str().is_empty())
            .enumerate()
            .any(|(depth, path)| self.matches_rules(path, is_dir || depth > 0))
    }

    pub(crate) fn excludes_name(&self, relative: &Path) -> bool {
        relative.components().any(|component| match component {
            Component::Normal(name) => {
                name == ".git" || (!self.include_node_modules && name == "node_modules")
            }
            Component::CurDir => false,
            _ => true,
        })
    }

    fn matches_rules(&self, path: &Path, is_dir: bool) -> bool {
        let absolute = self.root.join(path);
        path.ancestors()
            .skip(1)
            .filter_map(|parent| self.rules.get(parent))
            .map(|rules| rules.matched(&absolute, is_dir))
            .find(|matched| !matched.is_none())
            .is_some_and(|matched| matched.is_ignore())
    }
}

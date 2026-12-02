//! On-demand project stylesheet index. Building performs filesystem I/O and
//! parsing, so callers run it on a cancellable utility worker.
use super::lsp::DefinitionTarget;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    io,
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};
use tempest_lsp::{lifecycle::Encoding, sync::Position};
use tempest_project::DocumentKey;
use tempest_syntax::css_index::{self, Import, ImportKind, Kind, Name, Occurrence};
use tempest_text::Buffer;

const BUILD_DIRECTORIES: &[&str] = &[
    "dist", "build", "out", "target", ".next", ".nuxt", "coverage",
];
const FILE_LIMIT: u64 = super::file_policy::FILE_THRESHOLDS.large_file_bytes;

#[derive(Debug)]
struct Span {
    byte: usize,
    position: Position,
}

struct File {
    key: DocumentKey,
    stamp: Option<(SystemTime, u64)>,
    imports: Vec<Import>,
    definitions: HashMap<Name, Vec<Span>>,
}

pub struct Index {
    root: PathBuf,
    files: HashMap<PathBuf, Arc<File>>,
    names: HashMap<Name, Vec<PathBuf>>,
    classes: HashSet<String>,
}

impl Index {
    /// Root must be the canonical project path. Dirty buffers overlay eligible
    /// files, and a previous index can supply unchanged disk parses.
    pub fn build(
        root: &Path,
        mut dirty: HashMap<PathBuf, Buffer>,
        previous: Option<&Self>,
        cancelled: impl Fn() -> bool,
    ) -> io::Result<Option<Self>> {
        if cancelled() {
            return Ok(None);
        }
        let mut index = Self {
            root: root.to_owned(),
            files: HashMap::new(),
            names: HashMap::new(),
            classes: HashSet::new(),
        };
        let previous = previous.filter(|previous| previous.root == root);
        tempest_project::visit_project_files(root, BUILD_DIRECTORIES, &cancelled, |relative| {
            if css_index::is_stylesheet(relative) {
                let path = root.join(relative);
                let overlay = dirty.remove(relative);
                let stamp = overlay
                    .is_none()
                    .then(|| {
                        let meta = path.metadata().ok()?;
                        Some((meta.modified().ok()?, meta.len()))
                    })
                    .flatten();
                let cached = previous
                    .and_then(|previous| previous.files.get(relative))
                    .filter(|file| stamp.is_some() && file.stamp == stamp);
                let file = cached.cloned().or_else(|| {
                    let key = DocumentKey::new(&path).ok()?;
                    if key.path() != path {
                        return None;
                    }
                    let buffer = overlay.or_else(|| {
                        let bytes = tempest_project::read_bounded(&path, FILE_LIMIT).ok()?;
                        Some(Buffer::new(std::str::from_utf8(&bytes).ok()?))
                    })?;
                    File::parse(key, stamp, relative, &buffer, &cancelled).map(Arc::new)
                });
                if let Some(file) = file {
                    for name in file.definitions.keys() {
                        if name.kind == Kind::Class {
                            index.classes.insert(name.text.clone());
                        }
                        index
                            .names
                            .entry(name.clone())
                            .or_default()
                            .push(relative.to_owned());
                    }
                    index.files.insert(relative.to_owned(), file);
                }
            }
        })?;
        Ok((!cancelled()).then_some(index))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// A read-only query for consumers such as the unknown-class check.
    pub fn contains_class(&self, class: &str) -> bool {
        self.classes.contains(class)
    }

    #[cfg(test)]
    pub fn file_count(&self) -> usize {
        self.files.len()
    }

    pub(crate) fn indexed(&self, path: &Path) -> bool {
        self.files.contains_key(path)
    }

    /// Keep all matches in the first tier that has any. Resolve imports with
    /// the same inventory so imports cannot bypass project ignores.
    pub(crate) fn targets(&self, origin: &Path, reference: &Occurrence) -> Vec<DefinitionTarget> {
        let origin = origin.strip_prefix(&self.root).ok();
        let mut targets = Vec::new();
        if let Some(origin) = origin {
            if reference.namespace.is_none() {
                self.targets_in(origin, reference, true, &mut targets);
                if !targets.is_empty() {
                    return targets;
                }
            }
            let mut seen = HashSet::from([origin]);
            let mut pending = VecDeque::from([origin]);
            while let Some(path) = pending.pop_front() {
                let Some(file) = self.files.get(path) else {
                    continue;
                };
                for import in &file.imports {
                    if let Some(namespace) = &reference.namespace {
                        let matches = if path == origin {
                            matches!(&import.kind, ImportKind::Use(Some(alias)) if alias == namespace)
                        } else {
                            !matches!(import.kind, ImportKind::Use(_))
                        };
                        if !matches {
                            continue;
                        }
                    }
                    let candidates = css_index::import_candidates(path, &import.specifier);
                    if let Some(imported) = candidates.iter().find_map(|candidate| {
                        self.files
                            .get_key_value(candidate)
                            .map(|(path, _)| path.as_path())
                    }) && seen.insert(imported)
                    {
                        self.targets_in(imported, reference, false, &mut targets);
                        pending.push_back(imported);
                    }
                }
            }
            if !targets.is_empty() {
                return targets;
            }
        }
        if reference.namespace.is_none()
            && let Some(paths) = self.names.get(&reference.name)
        {
            let mut paths: Vec<_> = paths.iter().collect();
            paths.sort_unstable();
            for path in paths {
                self.targets_in(path, reference, origin == Some(path), &mut targets);
            }
        }
        targets
    }

    fn targets_in(
        &self,
        path: &Path,
        reference: &Occurrence,
        same_file: bool,
        targets: &mut Vec<DefinitionTarget>,
    ) {
        let Some(file) = self.files.get(path) else {
            return;
        };
        if let Some(spans) = file.definitions.get(&reference.name) {
            targets.extend(
                spans
                    .iter()
                    .filter(|span| !same_file || span.byte != reference.range.start)
                    .map(|span| DefinitionTarget {
                        key: file.key.clone(),
                        position: span.position,
                        encoding: Encoding::Utf8,
                    }),
            );
        }
    }
}

impl File {
    fn parse(
        key: DocumentKey,
        stamp: Option<(SystemTime, u64)>,
        path: &Path,
        buffer: &Buffer,
        cancelled: impl Fn() -> bool,
    ) -> Option<Self> {
        let mut definitions = HashMap::<_, Vec<_>>::new();
        let sheet = css_index::stylesheet_cancellable(path, &buffer.to_string(), &cancelled)?;
        for definition in sheet.definitions {
            if cancelled() {
                return None;
            }
            let byte = definition.range.start;
            let point = buffer.byte_to_utf8_position(byte);
            definitions.entry(definition.name).or_default().push(Span {
                byte,
                position: Position {
                    line: point.row,
                    character: point.column,
                },
            });
        }
        Some(Self {
            key,
            stamp,
            imports: sheet.imports,
            definitions,
        })
    }
}

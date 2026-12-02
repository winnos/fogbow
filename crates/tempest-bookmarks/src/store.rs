use crate::{
    anchor::{Context, Lines},
    migrate, track,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fmt,
    fs::{self, File, OpenOptions},
    io,
    path::{Component, Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use tempest_git::Head;
use tempest_project::atomic;
use tempest_text::AppliedEdit;

const VERSION: u32 = 2;
const BASE_LIST: ListId = ListId(1);

/// Identifies a list within a bookmark set.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub struct ListId(u64);

/// A named list in the active bookmark set.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct List {
    pub id: ListId,
    pub name: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub struct BookmarkId(u64);

impl BookmarkId {
    fn allocate(next_id: &mut u64) -> io::Result<Self> {
        let id = Self(*next_id);
        *next_id = next_id
            .checked_add(1)
            .ok_or_else(|| io::Error::other("Bookmark IDs exhausted"))?;
        Ok(id)
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize)]
pub struct Mnemonic(char);

impl Mnemonic {
    pub fn new(c: char) -> Option<Self> {
        match c.to_ascii_uppercase() {
            c @ ('0'..='9' | 'A'..='Z') => Some(Self(c)),
            _ => None,
        }
    }

    pub fn get(self) -> char {
        self.0
    }
}

impl<'de> Deserialize<'de> for Mnemonic {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::new(char::deserialize(deserializer)?)
            .ok_or_else(|| serde::de::Error::custom("Invalid bookmark mnemonic"))
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum Target {
    File,
    /// Zero-based line number.
    Line(usize),
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum AnchorState {
    Exact,
    Approximate,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Bookmark {
    pub id: BookmarkId,
    /// The list that contains this bookmark.
    pub list: ListId,
    /// Path relative to the project root.
    pub path: PathBuf,
    pub target: Target,
    pub mnemonic: Option<Mnemonic>,
    pub description: String,
    pub state: AnchorState,
}

/// A caller-supplied breakpoint. Its line is zero-based.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Breakpoint {
    /// Absolute or project-relative on input, project-relative in the returned view.
    pub path: PathBuf,
    pub line: usize,
}

/// Display data for one bookmark list or the read-only breakpoints list.
#[derive(Debug)]
pub enum ListView<'a> {
    Bookmarks {
        list: &'a List,
        bookmarks: Vec<&'a Bookmark>,
    },
    Breakpoints {
        groups: Vec<(PathBuf, Vec<Breakpoint>)>,
    },
}

pub struct NewBookmark<'a> {
    /// Absolute or project-relative path inside the project root.
    pub path: &'a Path,
    pub target: Target,
    /// Required for line bookmarks.
    pub text: Option<&'a str>,
    pub mnemonic: Option<Mnemonic>,
    pub description: &'a str,
    pub replace: bool,
}

#[derive(Debug)]
pub enum BookmarkError {
    Conflict {
        existing: BookmarkId,
    },
    OutsideProject,
    LineOutOfRange,
    UnknownBookmark,
    UnknownList,
    InvalidListName,
    DuplicateListName,
    DefaultList,
    /// The persisted set changed. Refresh the view before retrying the edit.
    ActiveSetChanged,
    Io(io::Error),
}

impl fmt::Display for BookmarkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Conflict { existing } => write!(f, "Conflicts with bookmark {}", existing.0),
            Self::OutsideProject => f.write_str("Bookmark path is outside the project"),
            Self::LineOutOfRange => f.write_str("Bookmark line is outside the document"),
            Self::UnknownBookmark => f.write_str("Unknown bookmark"),
            Self::UnknownList => f.write_str("Unknown bookmark list"),
            Self::InvalidListName => f.write_str("Bookmark list name is empty"),
            Self::DuplicateListName => f.write_str("Bookmark list name is already in use"),
            Self::DefaultList => f.write_str("Cannot delete the default bookmark list"),
            Self::ActiveSetChanged => f.write_str("The active bookmark set changed"),
            Self::Io(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for BookmarkError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for BookmarkError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// What happened when the store followed a reported git HEAD.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Switch {
    Unchanged,
    Restored,
    Forked,
}

/// Per-user bookmarks for one project. Persistent mutations use the latest snapshot.
pub struct BookmarkStore {
    root: PathBuf,
    file: PathBuf,
    data: StoreData,
    live_end_columns: HashMap<PathBuf, Vec<usize>>,
}

#[derive(Clone)]
struct StoreData {
    next_id: u64,
    next_list_id: u64,
    follow_branches: bool,
    active: usize,
    sets: Vec<BookmarkSet>,
}

#[derive(Clone)]
struct BookmarkSet {
    branch: Option<String>,
    lists: Vec<List>,
    default_list: ListId,
    bookmarks: Vec<Bookmark>,
    // A live edit can change a displayed line without changing its saved location.
    lines: HashMap<BookmarkId, StoredLine>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct StoredLine {
    row: usize,
    state: AnchorState,
    context: Context,
}

#[derive(Deserialize, Serialize)]
struct Snapshot {
    version: u32,
    root: PathBuf,
    next_id: u64,
    next_list_id: u64,
    follow_branches: bool,
    active: Option<String>,
    sets: Vec<SnapshotSet>,
}

#[derive(Deserialize, Serialize)]
struct SnapshotSet {
    branch: Option<String>,
    lists: Vec<List>,
    default_list: ListId,
    bookmarks: Vec<Entry>,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Entry {
    #[serde(flatten)]
    pub(super) bookmark: Bookmark,
    pub(super) anchor: Option<Context>,
}

impl BookmarkStore {
    pub fn open(app_support: &Path, project_root: &Path) -> Result<Self, BookmarkError> {
        let root = project_root.canonicalize()?;
        if !root.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Expected a project directory",
            )
            .into());
        }
        let bookmarks = app_support.join("bookmarks");
        fs::create_dir_all(app_support)?;
        let builder = &mut fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(&bookmarks) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists && bookmarks.is_dir() => {}
            Err(error) => return Err(error.into()),
        }
        let directory = bookmarks.join("v2");
        fs::create_dir_all(&directory)?;
        let hash = Sha256::digest(root.as_os_str().as_encoded_bytes());
        let file = directory.join(format!("{hash:x}.json"));
        let _lock = lock(&file)?;
        let data = StoreData::load_or_migrate(&file, &root)?;
        Ok(Self {
            root,
            file,
            data,
            live_end_columns: HashMap::new(),
        })
    }

    pub fn add(&mut self, bookmark: NewBookmark<'_>) -> Result<BookmarkId, BookmarkError> {
        let path = self.relative_path(bookmark.path)?;
        let anchor = match bookmark.target {
            Target::File => None,
            Target::Line(row) => {
                let text = bookmark.text.ok_or(BookmarkError::LineOutOfRange)?;
                let lines = Lines::new(text);
                let context = lines.context(row).ok_or(BookmarkError::LineOutOfRange)?;
                Some((
                    StoredLine {
                        row,
                        state: AnchorState::Exact,
                        context,
                    },
                    lines,
                ))
            }
        };
        let id = self.update(|data| {
            let existing = data
                .active()
                .bookmarks
                .iter()
                .position(|saved| saved.path == path && saved.target == bookmark.target);
            let id = if let Some(index) = existing {
                let id = data.active().bookmarks[index].id;
                if !bookmark.replace {
                    return Err(BookmarkError::Conflict { existing: id });
                }
                id
            } else {
                BookmarkId::allocate(&mut data.next_id)?
            };
            let data = data.active_mut();
            data.release_mnemonic(id, bookmark.mnemonic, bookmark.replace)?;
            let new = Bookmark {
                id,
                list: existing.map_or(data.default_list, |index| data.bookmarks[index].list),
                path: path.clone(),
                target: bookmark.target,
                mnemonic: bookmark.mnemonic,
                description: bookmark.description.to_owned(),
                state: AnchorState::Exact,
            };
            if let Some(index) = existing {
                data.bookmarks[index] = new;
            } else {
                data.bookmarks.push(new);
            }
            if let Some((anchor, _)) = &anchor {
                data.lines.insert(id, *anchor);
            }
            Ok(id)
        })?;
        if let Some((_, lines)) = anchor {
            self.remember_line_ends(path, &lines);
        }
        Ok(id)
    }

    pub fn remove(&mut self, id: BookmarkId) -> Result<(), BookmarkError> {
        self.update(|data| {
            let data = data.active_mut();
            let index = data.index(id)?;
            data.bookmarks.remove(index);
            data.lines.remove(&id);
            Ok(())
        })
    }

    pub fn set_description(
        &mut self,
        id: BookmarkId,
        description: &str,
    ) -> Result<(), BookmarkError> {
        self.update(|data| {
            let data = data.active_mut();
            let index = data.index(id)?;
            data.bookmarks[index].description = description.to_owned();
            Ok(())
        })
    }

    pub fn set_mnemonic(
        &mut self,
        id: BookmarkId,
        mnemonic: Option<Mnemonic>,
        replace: bool,
    ) -> Result<(), BookmarkError> {
        self.update(|data| {
            let data = data.active_mut();
            let index = data.index(id)?;
            data.release_mnemonic(id, mnemonic, replace)?;
            data.bookmarks[index].mnemonic = mnemonic;
            Ok(())
        })
    }

    pub fn bookmarks(&self) -> &[Bookmark] {
        &self.data.active().bookmarks
    }

    /// Whether the active set follows the repository's named branch.
    pub fn follow_branches(&self) -> bool {
        self.data.follow_branches
    }

    /// Enable branch following or freeze the currently active set.
    pub fn set_follow_branches(&mut self, follow: bool) -> Result<(), BookmarkError> {
        self.transaction(true, |data| {
            let changed = data.follow_branches != follow;
            data.follow_branches = follow;
            Ok(((), changed))
        })
    }

    /// The active set's branch, or None while using the base set.
    pub fn active_branch(&self) -> Option<&str> {
        self.data.active().branch.as_deref()
    }

    /// Apply a freshly read git HEAD and report whether the UI should reconcile open files.
    pub fn follow_head(&mut self, head: &Head) -> Result<Switch, BookmarkError> {
        let previous = self.active_branch().map(str::to_owned);
        let switch = self.transaction(true, |data| {
            let Some(branch) = head.branch.as_deref() else {
                return Ok((Switch::Unchanged, false));
            };
            if !data.follow_branches || data.active().branch.as_deref() == Some(branch) {
                return Ok((Switch::Unchanged, false));
            }
            if let Some(index) = data
                .sets
                .iter()
                .position(|set| set.branch.as_deref() == Some(branch))
            {
                data.active = index;
                return Ok((Switch::Restored, true));
            }
            let fork = data.sets[data.active].fork(branch, &mut data.next_id)?;
            data.active = data.sets.len();
            data.sets.push(fork);
            Ok((Switch::Forked, true))
        })?;
        if switch == Switch::Unchanged && self.active_branch() != previous.as_deref() {
            Ok(Switch::Restored)
        } else {
            Ok(switch)
        }
    }

    /// Lists in display order for the active set.
    pub fn lists(&self) -> &[List] {
        &self.data.active().lists
    }

    /// The list that receives new bookmarks in the active set.
    pub fn default_list(&self) -> ListId {
        self.data.active().default_list
    }

    /// Bookmarks in display order within the list. An unknown list is empty.
    pub fn in_list(&self, list: ListId) -> Vec<&Bookmark> {
        self.bookmarks()
            .iter()
            .filter(|bookmark| bookmark.list == list)
            .collect()
    }

    /// Append a named list to the active set and return its persistent ID.
    pub fn create_list(&mut self, name: &str) -> Result<ListId, BookmarkError> {
        self.update(|data| {
            let name = data.active().validate_list_name(name, None)?;
            let id = ListId(data.next_list_id);
            data.next_list_id = data
                .next_list_id
                .checked_add(1)
                .ok_or_else(|| io::Error::other("Bookmark list IDs exhausted"))?;
            data.active_mut().lists.push(List {
                id,
                name: name.to_owned(),
            });
            Ok(id)
        })
    }

    /// Change a list's display name without changing its ID or position.
    pub fn rename_list(&mut self, id: ListId, name: &str) -> Result<(), BookmarkError> {
        self.transaction(false, |data| {
            let set = data.active_mut();
            let index = set.list_index(id)?;
            let name = set.validate_list_name(name, Some(id))?;
            let list = &mut set.lists[index];
            if list.name == name {
                return Ok(((), false));
            }
            list.name = name.to_owned();
            Ok(((), true))
        })
    }

    /// Route subsequent new bookmarks to this list.
    pub fn set_default_list(&mut self, id: ListId) -> Result<(), BookmarkError> {
        self.transaction(false, |data| {
            let set = data.active_mut();
            set.list_index(id)?;
            let changed = set.default_list != id;
            set.default_list = id;
            Ok(((), changed))
        })
    }

    /// Delete a list and its bookmarks. Choose another default before deleting the current one.
    pub fn delete_list(&mut self, id: ListId) -> Result<(), BookmarkError> {
        self.update(|data| {
            let set = data.active_mut();
            let index = set.list_index(id)?;
            if set.default_list == id {
                return Err(BookmarkError::DefaultList);
            }
            set.lists.remove(index);
            set.bookmarks.retain(|bookmark| {
                if bookmark.list == id {
                    set.lines.remove(&bookmark.id);
                    false
                } else {
                    true
                }
            });
            Ok(())
        })
    }

    /// Group one list by first file appearance, preserving bookmark order within each file.
    pub fn grouped(&self, list: ListId) -> Vec<(PathBuf, Vec<&Bookmark>)> {
        group_by_file(self.in_list(list), |bookmark| &bookmark.path)
    }

    /// Build the display lists and append one read-only view from the caller's breakpoints.
    pub fn views(&self, breakpoints: &[Breakpoint]) -> Vec<ListView<'_>> {
        let mut views: Vec<_> = self
            .lists()
            .iter()
            .map(|list| ListView::Bookmarks {
                list,
                bookmarks: self.in_list(list.id),
            })
            .collect();
        let breakpoints = breakpoints.iter().filter_map(|point| {
            self.relative_path(&point.path).ok().map(|path| Breakpoint {
                path,
                line: point.line,
            })
        });
        views.push(ListView::Breakpoints {
            groups: group_by_file(breakpoints, |point| &point.path),
        });
        views
    }

    /// Move a bookmark to a zero-based index within a list after removing it from its old position.
    /// A missing index or an index past the end appends.
    pub fn move_to_list(
        &mut self,
        id: BookmarkId,
        list: ListId,
        index: Option<usize>,
    ) -> Result<(), BookmarkError> {
        self.transaction(false, |data| {
            let set = data.active_mut();
            let current = set.index(id)?;
            set.list_index(list)?;
            let bookmarks = &mut set.bookmarks;
            if bookmarks[current].list == list {
                let before = bookmarks[..current]
                    .iter()
                    .filter(|item| item.list == list)
                    .count();
                let after = bookmarks[current + 1..]
                    .iter()
                    .filter(|item| item.list == list)
                    .count();
                let end = before + after;
                if index.unwrap_or(end).min(end) == before {
                    return Ok(((), false));
                }
            }

            let mut bookmark = bookmarks.remove(current);
            bookmark.list = list;
            let mut positions = bookmarks
                .iter()
                .enumerate()
                .filter_map(|(position, item)| (item.list == list).then_some(position));
            let insertion = index
                .and_then(|index| positions.nth(index))
                .unwrap_or_else(|| {
                    bookmarks
                        .iter()
                        .rposition(|item| item.list == list)
                        .map_or(bookmarks.len(), |position| position + 1)
                });
            bookmarks.insert(insertion, bookmark);
            Ok(((), true))
        })
    }

    /// Move one position toward the beginning of the bookmark's own list.
    pub fn move_up(&mut self, id: BookmarkId) -> Result<(), BookmarkError> {
        self.move_adjacent(id, true)
    }

    /// Move one position toward the end of the bookmark's own list.
    pub fn move_down(&mut self, id: BookmarkId) -> Result<(), BookmarkError> {
        self.move_adjacent(id, false)
    }

    fn move_adjacent(&mut self, id: BookmarkId, up: bool) -> Result<(), BookmarkError> {
        self.transaction(false, |data| {
            let set = data.active_mut();
            let current = set.index(id)?;
            let bookmarks = &mut set.bookmarks;
            let list = bookmarks[current].list;
            let same_list = |item: &Bookmark| item.list == list;
            let neighbor = if up {
                bookmarks[..current].iter().rposition(same_list)
            } else {
                bookmarks[current + 1..]
                    .iter()
                    .position(same_list)
                    .map(|offset| current + 1 + offset)
            };
            if let Some(neighbor) = neighbor {
                bookmarks.swap(current, neighbor);
            }
            Ok(((), neighbor.is_some()))
        })
    }

    /// Rekey bookmarks in the active set after moving a file or directory.
    pub fn move_path(&mut self, from: &Path, to: &Path) -> Result<(), BookmarkError> {
        // Resolve the parents to preserve the source spelling after a case-only rename.
        let relative_entry = |path: &Path| -> Result<PathBuf, BookmarkError> {
            let path = self.root.join(path);
            let name = path.file_name().ok_or(BookmarkError::OutsideProject)?;
            let parent = path
                .parent()
                .ok_or(BookmarkError::OutsideProject)?
                .canonicalize()?;
            let relative = parent
                .strip_prefix(&self.root)
                .map_err(|_| BookmarkError::OutsideProject)?;
            Ok(relative.join(name))
        };
        let from = relative_entry(from)?;
        let to = relative_entry(to)?;
        if from == to {
            return Ok(());
        }
        let live_paths: Vec<_> = self
            .live_end_columns
            .extract_if(|path, _| path.starts_with(&from))
            .collect();
        let result = self.transaction(false, |data| {
            let mut changed = false;
            for bookmark in &mut data.active_mut().bookmarks {
                if let Ok(suffix) = bookmark.path.strip_prefix(&from) {
                    bookmark.path = if suffix.as_os_str().is_empty() {
                        to.clone()
                    } else {
                        to.join(suffix)
                    };
                    changed = true;
                }
            }
            Ok(((), changed))
        });
        if !matches!(result, Err(BookmarkError::ActiveSetChanged)) {
            for (path, columns) in live_paths {
                let path = if result.is_ok() {
                    to.join(path.strip_prefix(&from).unwrap())
                } else {
                    path
                };
                if self.bookmarks().iter().any(|bookmark| {
                    bookmark.path == path && matches!(bookmark.target, Target::Line(_))
                }) {
                    self.live_end_columns.insert(path, columns);
                }
            }
        }
        result
    }

    pub fn in_file(&self, path: &Path) -> Vec<&Bookmark> {
        let Ok(relative) = self.relative_path(path) else {
            return Vec::new();
        };
        self.bookmarks()
            .iter()
            .filter(|bookmark| bookmark.path == relative)
            .collect()
    }

    pub fn by_mnemonic(&self, mnemonic: Mnemonic) -> Option<&Bookmark> {
        self.bookmarks()
            .iter()
            .find(|bookmark| bookmark.mnemonic == Some(mnemonic))
    }

    /// Live edits to an open document. In memory only.
    pub fn apply_edits(&mut self, path: &Path, edits: &[AppliedEdit]) {
        let Ok(path) = self.relative_path(path) else {
            return;
        };
        let mut columns = self.live_end_columns.remove(&path);
        for edit in edits {
            let end_column = columns
                .as_mut()
                .and_then(|columns| track::update_end_columns(columns, edit));
            if end_column.is_none() {
                columns = None;
            }
            let data = self.data.active_mut();
            for bookmark in &mut data.bookmarks {
                if bookmark.path == path
                    && let Target::Line(row) = &mut bookmark.target
                {
                    let context = data.lines[&bookmark.id].context;
                    track::apply(row, &mut bookmark.state, end_column, context, edit);
                }
            }
        }
        if let Some(columns) = columns {
            self.live_end_columns.insert(path, columns);
        }
    }

    /// Document saved or closed: refresh content anchors from `text` and persist.
    pub fn sync(&mut self, path: &Path, text: &str) -> Result<(), BookmarkError> {
        let path = self.relative_path(path)?;
        let lines = Lines::new(text);
        self.update(|data| {
            let data = data.active_mut();
            for bookmark in &mut data.bookmarks {
                if bookmark.path == path
                    && let Target::Line(row) = bookmark.target
                {
                    let context = lines.context(row).ok_or(BookmarkError::LineOutOfRange)?;
                    bookmark.state = AnchorState::Exact;
                    data.lines.insert(
                        bookmark.id,
                        StoredLine {
                            row,
                            state: bookmark.state,
                            context,
                        },
                    );
                }
            }
            Ok(())
        })?;
        self.remember_line_ends(path, &lines);
        Ok(())
    }

    /// Persist the rows captured with a save snapshot while keeping newer live positions.
    pub fn sync_saved(
        &mut self,
        path: &Path,
        text: &str,
        positions: &[(BookmarkId, usize)],
    ) -> Result<(), BookmarkError> {
        let path = self.relative_path(path)?;
        let lines = Lines::new(text);
        self.transaction(false, |data| {
            let data = data.active_mut();
            let mut changed = false;
            for &(id, row) in positions {
                if data
                    .bookmarks
                    .iter()
                    .any(|bookmark| bookmark.id == id && bookmark.path == path)
                    && let Some(saved) = data.lines.get_mut(&id)
                {
                    let context = lines.context(row).ok_or(BookmarkError::LineOutOfRange)?;
                    let line = StoredLine {
                        row,
                        state: AnchorState::Exact,
                        context,
                    };
                    changed |= *saved != line;
                    *saved = line;
                }
            }
            Ok(((), changed))
        })
    }

    /// File opened or reloaded from disk: re-anchor against `text` and persist if anything moved.
    pub fn reconcile(&mut self, path: &Path, text: &str) -> Result<(), BookmarkError> {
        let path = self.relative_path(path)?;
        let lines = Lines::new(text);
        self.transaction(false, |data| {
            let data = data.active_mut();
            let mut changed = false;
            for bookmark in data
                .bookmarks
                .iter_mut()
                .filter(|bookmark| bookmark.path == path)
            {
                let Some(saved) = data.lines.get_mut(&bookmark.id) else {
                    continue;
                };
                let (row, state) = match lines.locate(saved.row, saved.context) {
                    Some(row) => (row, AnchorState::Exact),
                    None => (saved.row.min(lines.last()), AnchorState::Approximate),
                };
                let resolved = StoredLine {
                    row,
                    state,
                    ..*saved
                };
                changed |= *saved != resolved;
                *saved = resolved;
                bookmark.target = Target::Line(row);
                bookmark.state = state;
            }
            Ok(((), changed))
        })?;
        self.remember_line_ends(path, &lines);
        Ok(())
    }

    fn remember_line_ends(&mut self, path: PathBuf, lines: &Lines<'_>) {
        if self
            .data
            .active()
            .bookmarks
            .iter()
            .any(|bookmark| bookmark.path == path && matches!(bookmark.target, Target::Line(_)))
        {
            self.live_end_columns.insert(path, lines.end_columns());
        }
    }

    fn update<T>(
        &mut self,
        change: impl FnOnce(&mut StoreData) -> Result<T, BookmarkError>,
    ) -> Result<T, BookmarkError> {
        self.transaction(false, |data| Ok((change(data)?, true)))
    }

    fn transaction<T>(
        &mut self,
        adopt_active_set: bool,
        change: impl FnOnce(&mut StoreData) -> Result<(T, bool), BookmarkError>,
    ) -> Result<T, BookmarkError> {
        let _lock = lock(&self.file)?;
        let mut data = StoreData::load_or_migrate(&self.file, &self.root)?;
        if data.active().branch == self.data.active().branch {
            data.active_mut().restore_live_lines(self.data.active());
        } else {
            self.live_end_columns.clear();
            if !adopt_active_set {
                self.data = data;
                return Err(BookmarkError::ActiveSetChanged);
            }
            self.data = data.clone();
        }
        let (result, changed) = change(&mut data)?;
        if changed {
            data.persist(&self.file, &self.root)?;
        }
        if data.active().branch != self.data.active().branch {
            self.live_end_columns.clear();
        } else if !self.live_end_columns.is_empty() {
            let anchored_paths: HashSet<_> = data
                .active()
                .bookmarks
                .iter()
                .filter(|bookmark| matches!(bookmark.target, Target::Line(_)))
                .map(|bookmark| bookmark.path.as_path())
                .collect();
            self.live_end_columns
                .retain(|path, _| anchored_paths.contains(path.as_path()));
        }
        self.data = data;
        Ok(result)
    }

    fn relative_path(&self, path: &Path) -> Result<PathBuf, BookmarkError> {
        let path = self.root.join(path);
        // Resolve links in the existing prefix even if the target is an unsaved file.
        for prefix in path.ancestors() {
            match prefix.canonicalize() {
                Ok(canonical) => {
                    let relative = canonical
                        .strip_prefix(&self.root)
                        .map_err(|_| BookmarkError::OutsideProject)?;
                    let suffix = path.strip_prefix(prefix).expect("ancestor is a prefix");
                    if suffix
                        .components()
                        .any(|part| !matches!(part, Component::Normal(_)))
                    {
                        return Err(BookmarkError::OutsideProject);
                    }
                    let relative = relative.join(suffix).components().collect::<PathBuf>();
                    return valid_relative(&relative)
                        .then_some(relative)
                        .ok_or(BookmarkError::OutsideProject);
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    match prefix.symlink_metadata() {
                        Ok(_) => return Err(BookmarkError::OutsideProject),
                        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                        Err(error) => return Err(error.into()),
                    }
                }
                Err(error) => return Err(error.into()),
            }
        }
        Err(BookmarkError::OutsideProject)
    }
}

impl StoreData {
    fn active(&self) -> &BookmarkSet {
        &self.sets[self.active]
    }

    fn active_mut(&mut self) -> &mut BookmarkSet {
        &mut self.sets[self.active]
    }

    fn empty_snapshot(root: &Path) -> Snapshot {
        Snapshot {
            version: VERSION,
            root: root.to_owned(),
            next_id: 1,
            next_list_id: 2,
            follow_branches: true,
            active: None,
            sets: vec![SnapshotSet {
                branch: None,
                lists: vec![List {
                    id: BASE_LIST,
                    name: "Bookmarks".into(),
                }],
                default_list: BASE_LIST,
                bookmarks: Vec::new(),
            }],
        }
    }

    // Both callers hold the v2 lock before we look at v1.
    fn load_or_migrate(file: &Path, root: &Path) -> io::Result<Self> {
        match file.symlink_metadata() {
            Ok(metadata) => {
                if metadata.is_file()
                    && let Ok(snapshot) = serde_json::from_slice::<Snapshot>(&fs::read(file)?)
                {
                    if snapshot.root != root {
                        return Ok(Self::empty(root));
                    }
                    if let Some(data) = snapshot.into_data() {
                        return Ok(data);
                    }
                }
                quarantine(file)?;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }

        let v1_file = file
            .parent()
            .expect("snapshot directory")
            .with_file_name("v1")
            .join(file.file_name().expect("snapshot filename"));
        if let Some((next_id, bookmarks)) = migrate::load_v1(&v1_file, root, BASE_LIST)? {
            let mut snapshot = Self::empty_snapshot(root);
            snapshot.next_id = next_id;
            snapshot.sets[0].bookmarks = bookmarks;
            if let Some(data) = snapshot.into_data() {
                data.persist(file, root)?;
                return Ok(data);
            }
        }
        Ok(Self::empty(root))
    }

    fn empty(root: &Path) -> Self {
        Self::empty_snapshot(root)
            .into_data()
            .expect("valid empty snapshot")
    }

    fn persist(&self, file: &Path, root: &Path) -> io::Result<()> {
        let snapshot = Snapshot {
            version: VERSION,
            root: root.to_owned(),
            next_id: self.next_id,
            next_list_id: self.next_list_id,
            follow_branches: self.follow_branches,
            active: self.active().branch.clone(),
            sets: self.sets.iter().map(BookmarkSet::snapshot).collect(),
        };
        atomic::write(file, &serde_json::to_vec(&snapshot)?)
    }
}

impl BookmarkSet {
    fn fork(&self, branch: &str, next_id: &mut u64) -> io::Result<Self> {
        let mut fork = self.clone();
        fork.branch = Some(branch.to_owned());
        fork.lines.clear();
        for bookmark in &mut fork.bookmarks {
            let saved = self.lines.get(&bookmark.id);
            bookmark.id = BookmarkId::allocate(next_id)?;
            if let Some(line) = saved {
                // Fork from the saved anchor; the old set may have unsaved display positions.
                bookmark.target = Target::Line(line.row);
                bookmark.state = line.state;
                fork.lines.insert(bookmark.id, *line);
            }
        }
        Ok(fork)
    }

    fn snapshot(&self) -> SnapshotSet {
        SnapshotSet {
            branch: self.branch.clone(),
            lists: self.lists.clone(),
            default_list: self.default_list,
            bookmarks: self
                .bookmarks
                .iter()
                .cloned()
                .map(|mut bookmark| {
                    let anchor = self.lines.get(&bookmark.id).map(|line| {
                        bookmark.target = Target::Line(line.row);
                        bookmark.state = line.state;
                        line.context
                    });
                    Entry { bookmark, anchor }
                })
                .collect(),
        }
    }

    fn restore_live_lines(&mut self, previous: &Self) {
        let live: HashMap<_, _> = previous
            .bookmarks
            .iter()
            .filter_map(|bookmark| {
                let saved = previous.lines.get(&bookmark.id)?;
                Some((bookmark.id, (bookmark, saved)))
            })
            .collect();

        // Keep unsaved positions only where another store has not changed the saved anchor.
        for bookmark in &mut self.bookmarks {
            if let Some(&(local, saved)) = live.get(&bookmark.id)
                && self.lines.get(&bookmark.id) == Some(saved)
            {
                bookmark.target = local.target;
                bookmark.state = local.state;
            }
        }
    }

    fn list_index(&self, id: ListId) -> Result<usize, BookmarkError> {
        self.lists
            .iter()
            .position(|list| list.id == id)
            .ok_or(BookmarkError::UnknownList)
    }

    fn validate_list_name<'a>(
        &self,
        name: &'a str,
        except: Option<ListId>,
    ) -> Result<&'a str, BookmarkError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(BookmarkError::InvalidListName);
        }
        if self
            .lists
            .iter()
            .any(|list| Some(list.id) != except && list.name == name)
        {
            return Err(BookmarkError::DuplicateListName);
        }
        Ok(name)
    }

    fn index(&self, id: BookmarkId) -> Result<usize, BookmarkError> {
        self.bookmarks
            .iter()
            .position(|bookmark| bookmark.id == id)
            .ok_or(BookmarkError::UnknownBookmark)
    }

    fn release_mnemonic(
        &mut self,
        id: BookmarkId,
        mnemonic: Option<Mnemonic>,
        replace: bool,
    ) -> Result<(), BookmarkError> {
        if mnemonic.is_some()
            && let Some(holder) = self
                .bookmarks
                .iter_mut()
                .find(|bookmark| bookmark.id != id && bookmark.mnemonic == mnemonic)
        {
            if !replace {
                return Err(BookmarkError::Conflict {
                    existing: holder.id,
                });
            }
            holder.mnemonic = None;
        }
        Ok(())
    }
}

impl Snapshot {
    fn into_data(self) -> Option<StoreData> {
        if self.version != VERSION || self.next_id == 0 || self.next_list_id == 0 {
            return None;
        }
        let active = self.sets.iter().position(|set| set.branch == self.active)?;
        let mut branches = HashSet::new();
        for set in &self.sets {
            if !branches.insert(set.branch.as_deref()) {
                return None;
            }
        }
        if !branches.contains(&None) {
            return None;
        }
        let mut ids = HashSet::new();
        let sets = self
            .sets
            .into_iter()
            .map(|set| set.into_set(self.next_id, self.next_list_id, &mut ids))
            .collect::<Option<_>>()?;
        Some(StoreData {
            next_id: self.next_id,
            next_list_id: self.next_list_id,
            follow_branches: self.follow_branches,
            active,
            sets,
        })
    }
}

impl SnapshotSet {
    fn into_set(
        self,
        next_id: u64,
        next_list_id: u64,
        ids: &mut HashSet<BookmarkId>,
    ) -> Option<BookmarkSet> {
        let mut lists = HashSet::new();
        let mut names = HashSet::new();
        for list in &self.lists {
            if list.id.0 == 0
                || list.id.0 >= next_list_id
                || !lists.insert(list.id)
                || list.name.is_empty()
                || list.name.trim() != list.name
                || !names.insert(&list.name)
            {
                return None;
            }
        }
        if !lists.contains(&self.default_list) {
            return None;
        }
        let mut mnemonics = HashSet::new();
        let mut lines = HashMap::new();
        let mut bookmarks = Vec::new();
        for Entry { bookmark, anchor } in self.bookmarks {
            if bookmark.id.0 == 0
                || bookmark.id.0 >= next_id
                || !ids.insert(bookmark.id)
                || !lists.contains(&bookmark.list)
                || !valid_relative(&bookmark.path)
                || bookmark.mnemonic.is_some_and(|m| !mnemonics.insert(m))
            {
                return None;
            }
            match (bookmark.target, anchor) {
                (Target::Line(row), Some(context)) => {
                    lines.insert(
                        bookmark.id,
                        StoredLine {
                            row,
                            state: bookmark.state,
                            context,
                        },
                    );
                }
                (Target::File, None) if bookmark.state == AnchorState::Exact => {}
                _ => return None,
            }
            bookmarks.push(bookmark);
        }
        Some(BookmarkSet {
            branch: self.branch,
            lists: self.lists,
            default_list: self.default_list,
            bookmarks,
            lines,
        })
    }
}

fn group_by_file<T>(
    items: impl IntoIterator<Item = T>,
    path: impl Fn(&T) -> &Path,
) -> Vec<(PathBuf, Vec<T>)> {
    let mut indices = HashMap::new();
    let mut groups = Vec::<(PathBuf, Vec<T>)>::new();
    for item in items {
        let path = path(&item);
        let index = if let Some(&index) = indices.get(path) {
            index
        } else {
            let index = groups.len();
            indices.insert(path.to_owned(), index);
            groups.push((path.to_owned(), Vec::new()));
            index
        };
        groups[index].1.push(item);
    }
    groups
}

fn valid_relative(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

pub(super) fn lock(file: &Path) -> io::Result<File> {
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(file.with_extension("lock"))?;
    lock.lock()?;
    Ok(lock)
}

fn quarantine(file: &Path) -> io::Result<()> {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let mut name = file.as_os_str().to_owned();
    name.push(format!(".corrupt-{millis}"));
    let mut backup = PathBuf::from(&name);
    for suffix in 1.. {
        match backup.symlink_metadata() {
            Err(error) if error.kind() == io::ErrorKind::NotFound => break,
            Err(error) => return Err(error),
            Ok(_) => {
                let mut unique = name.clone();
                unique.push(format!("-{suffix}"));
                backup = PathBuf::from(unique);
            }
        }
    }
    fs::rename(file, backup)?;
    let parent = file
        .parent()
        .ok_or_else(|| io::Error::other("Missing bookmark directory"))?;
    File::open(parent)?.sync_all()
}

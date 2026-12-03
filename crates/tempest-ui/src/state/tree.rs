//! Lazy tree state. Directory vectors are adopted as one shared allocation;
//! only expanded branches are indexed, never every entry in a large directory.
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
};
use tempest_project::{DirectoryEntry, IgnoreMatcher};

pub(crate) const PARALLEL_FILTER_THRESHOLD: usize = 1_024;

pub(crate) fn filter_entries(
    entries: Arc<Vec<DirectoryEntry>>,
    relative: &Path,
    matcher: &IgnoreMatcher,
) -> Arc<Vec<DirectoryEntry>> {
    let mark = |entries: &[DirectoryEntry], keep: &mut [bool]| {
        let mut path = relative.to_owned();
        for (entry, keep) in entries.iter().zip(keep) {
            path.push(&entry.name);
            *keep = !matcher.is_ignored(&path, entry.is_dir);
            path.pop();
        }
    };
    let mut keep = vec![true; entries.len()];
    if entries.len() > PARALLEL_FILTER_THRESHOLD {
        let workers = std::thread::available_parallelism().map_or(1, usize::from);
        let chunk = entries.len().div_ceil(workers);
        std::thread::scope(|scope| {
            let mut chunks = entries.chunks(chunk).zip(keep.chunks_mut(chunk));
            if let Some((first, flags)) = chunks.next() {
                for (entries, keep) in chunks {
                    scope.spawn(move || mark(entries, keep));
                }
                mark(first, flags);
            }
        });
    } else {
        mark(&entries, &mut keep);
    }
    if keep.iter().all(|&keep| keep) {
        return entries;
    }
    Arc::new(match Arc::try_unwrap(entries) {
        Ok(mut entries) => {
            let mut keep = keep.into_iter();
            entries.retain(|_| keep.next().unwrap());
            entries
        }
        Err(entries) => entries
            .iter()
            .zip(keep)
            .filter(|(_, keep)| *keep)
            .map(|(entry, _)| entry.clone())
            .collect(),
    })
}

pub type NodeKey = Vec<usize>;
// A reserved first component keeps scratch keys independent of project listing indices.
pub(crate) const SCRATCHES_KEY: &[usize] = &[usize::MAX];
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListingRequest {
    pub key: NodeKey,
    pub path: PathBuf,
    generation: u64,
}
pub enum ListingCompletion {
    Applied(Option<KeyRemap>),
    Retry(ListingRequest),
    Stale,
}

pub struct KeyRemap {
    parent: NodeKey,
    previous: Arc<Vec<DirectoryEntry>>,
    next: Arc<Vec<DirectoryEntry>>,
}
impl KeyRemap {
    fn entry(&self, old: usize, require_directory: bool) -> Option<usize> {
        let entry = self.previous.get(old)?;
        let find = |is_dir| entry_index(&self.next, &entry.name, is_dir);
        if require_directory {
            find(true)
        } else {
            find(entry.is_dir).or_else(|| find(!entry.is_dir))
        }
    }

    pub fn key(&self, mut key: NodeKey) -> Option<NodeKey> {
        if key.starts_with(SCRATCHES_KEY) && self.parent.is_empty() {
            return Some(key);
        }
        if let Some(rest) = key.strip_prefix(self.parent.as_slice())
            && let Some((&index, suffix)) = rest.split_first()
        {
            key[self.parent.len()] = self.entry(index, !suffix.is_empty())?;
        }
        Some(key)
    }
}

fn entry_index(entries: &[DirectoryEntry], name: &std::ffi::OsStr, is_dir: bool) -> Option<usize> {
    // Directory listings sort folders first, then by name. Filtering preserves that order.
    entries
        .binary_search_by(|other| {
            is_dir
                .cmp(&other.is_dir)
                .then_with(|| other.name.as_os_str().cmp(name))
        })
        .ok()
}
#[derive(Default)]
struct Branch {
    open: bool,
    pending: Option<u64>,
    entries: Option<Arc<Vec<DirectoryEntry>>>,
    error: Option<String>,
    children: BTreeMap<usize, Branch>,
}
impl Branch {
    fn visible_len(&self) -> usize {
        if !self.open {
            return 0;
        }
        self.entries.as_ref().map_or(0, |entries| entries.len())
            + self
                .children
                .values()
                .map(Branch::visible_len)
                .sum::<usize>()
    }
    fn at(&self, mut index: usize, prefix: &mut NodeKey) -> Option<TreeRow<'_>> {
        if !self.open {
            return None;
        }
        let entries = self.entries.as_ref()?;
        for (&entry_index, child) in &self.children {
            let count = child.visible_len();
            if index <= entry_index {
                break;
            }
            if index <= entry_index + count {
                prefix.push(entry_index);
                return child.at(index - entry_index - 1, prefix);
            }
            index -= count;
        }
        let entry = entries.get(index)?;
        prefix.push(index);
        let child = self.children.get(&index);
        Some(TreeRow {
            key: prefix.clone(),
            entry,
            depth: prefix.len() - 1,
            expanded: child.is_some_and(|child| child.open),
            pending: child.is_some_and(|child| child.pending.is_some()),
            route: None,
        })
    }
    fn branch_mut(&mut self, key: &[usize]) -> Option<&mut Branch> {
        match key.split_first() {
            Some((index, rest)) => self.children.get_mut(index)?.branch_mut(rest),
            None => Some(self),
        }
    }

    fn branch(&self, key: &[usize]) -> Option<&Branch> {
        match key.split_first() {
            Some((index, rest)) => self.children.get(index)?.branch(rest),
            None => Some(self),
        }
    }

    fn collect_listings(&self, path: &Path, paths: &mut Vec<PathBuf>) {
        if self.pending.is_some() || self.entries.is_some() {
            paths.push(path.to_owned());
        }
        if let Some(entries) = &self.entries {
            for (&index, child) in &self.children {
                child.collect_listings(&entries[index].path, paths);
            }
        }
    }
}
pub struct TreeRow<'a> {
    pub key: NodeKey,
    pub entry: &'a DirectoryEntry,
    pub depth: usize,
    pub expanded: bool,
    pub pending: bool,
    pub route: Option<Arc<str>>,
}
pub struct TreeState {
    root_path: PathBuf,
    root: Branch,
    selected: Option<NodeKey>,
    listing_generation: u64,
    scratches: Option<DirectoryEntry>,
    scratch_files: Branch,
    sveltekit: bool,
}
impl TreeState {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root_path: root,
            root: Branch {
                open: true,
                ..Default::default()
            },
            selected: None,
            listing_generation: 0,
            scratches: None,
            scratch_files: Branch::default(),
            sveltekit: false,
        }
    }
    pub fn request_root(&mut self) -> Option<ListingRequest> {
        if self.root.pending.is_some() || self.root.entries.is_some() {
            return None;
        }
        self.request_listing(vec![], self.root_path.clone())
    }
    pub fn root_loaded(&self) -> bool {
        self.root.entries.is_some()
    }
    pub fn root_error(&self) -> Option<&str> {
        self.root.error.as_deref()
    }
    pub fn len(&self) -> usize {
        self.root.visible_len()
            + usize::from(self.has_scratches())
            + self.scratch_files.visible_len()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub(crate) fn set_sveltekit(&mut self, declared: bool) -> bool {
        std::mem::replace(&mut self.sveltekit, declared) != declared
    }
    pub fn row(&self, index: usize) -> Option<TreeRow<'_>> {
        if let Some(mut row) = self.root.at(index, &mut vec![]) {
            if self.sveltekit && !row.entry.is_dir {
                row.route = row
                    .entry
                    .path
                    .strip_prefix(&self.root_path)
                    .ok()
                    .and_then(super::sveltekit::route_label);
            }
            return Some(row);
        }
        let folder = self.scratches.as_ref()?;
        match index.checked_sub(self.root.visible_len())? {
            0 => Some(TreeRow {
                key: SCRATCHES_KEY.to_vec(),
                entry: folder,
                depth: 0,
                expanded: self.scratch_files.open,
                pending: false,
                route: None,
            }),
            offset => self
                .scratch_files
                .at(offset - 1, &mut SCRATCHES_KEY.to_vec()),
        }
    }
    pub fn selected(&self) -> Option<&[usize]> {
        self.selected.as_deref()
    }
    pub fn select(&mut self, key: NodeKey) {
        self.selected = Some(key);
    }
    pub fn index_for_key(&self, key: &[usize]) -> Option<usize> {
        if let Some(rest) = key.strip_prefix(SCRATCHES_KEY) {
            self.scratches.as_ref()?;
            let start = self.root.visible_len();
            return match rest {
                [] => Some(start),
                [index] if *index < self.scratch_files.visible_len() => Some(start + index + 1),
                _ => None,
            };
        }
        let mut branch = &self.root;
        let mut index = 0;
        for (depth, &part) in key.iter().enumerate() {
            if !branch.open || part >= branch.entries.as_ref()?.len() {
                return None;
            }
            index += part
                + usize::from(depth > 0)
                + branch
                    .children
                    .range(..part)
                    .map(|(_, child)| child.visible_len())
                    .sum::<usize>();
            if depth + 1 < key.len() {
                branch = branch.children.get(&part)?;
            }
        }
        (!key.is_empty()).then_some(index)
    }
    pub fn row_for_key(&self, key: &[usize]) -> Option<&DirectoryEntry> {
        if let Some(rest) = key.strip_prefix(SCRATCHES_KEY) {
            // The synthetic header is not an item that file commands can target.
            return match rest {
                [index] if self.scratch_files.open => {
                    self.scratch_files.entries.as_ref()?.get(*index)
                }
                _ => None,
            };
        }
        let (last, parent) = key.split_last()?;
        let mut branch = &self.root;
        for index in parent {
            branch = branch.children.get(index)?;
        }
        branch.entries.as_ref()?.get(*last)
    }
    pub fn toggle(&mut self, key: &[usize]) -> Option<ListingRequest> {
        let path = self
            .row_for_key(key)
            .filter(|entry| entry.is_dir)?
            .path
            .clone();
        let (last, parent) = key.split_last()?;
        let branch = self
            .root
            .branch_mut(parent)?
            .children
            .entry(*last)
            .or_default();
        branch.open = !branch.open;
        if !branch.open || branch.pending.is_some() || branch.entries.is_some() {
            return None;
        }
        self.request_listing(key.to_vec(), path)
    }

    fn request_listing(&mut self, key: NodeKey, path: PathBuf) -> Option<ListingRequest> {
        let branch = self.root.branch_mut(&key)?;
        self.listing_generation += 1;
        branch.pending = Some(self.listing_generation);
        branch.error = None;
        Some(ListingRequest {
            key,
            path,
            generation: self.listing_generation,
        })
    }

    pub fn complete(
        &mut self,
        request: &ListingRequest,
        result: Result<Arc<Vec<DirectoryEntry>>, String>,
    ) -> ListingCompletion {
        let path = if request.key.is_empty() {
            Some(self.root_path.as_path())
        } else {
            self.row_for_key(&request.key)
                .filter(|entry| entry.is_dir)
                .map(|entry| entry.path.as_path())
        };
        if path != Some(request.path.as_path()) {
            if let Some(key) = self.resolve_path(&request.path, false)
                && self.root.branch(&key).and_then(|branch| branch.pending)
                    == Some(request.generation)
                && let Some(retry) = self.request_listing(key, request.path.clone())
            {
                return ListingCompletion::Retry(retry);
            }
            return ListingCompletion::Stale;
        }
        let Some(branch) = self.root.branch_mut(&request.key) else {
            return ListingCompletion::Stale;
        };
        if branch.pending != Some(request.generation) {
            return ListingCompletion::Stale;
        }
        branch.pending = None;
        match result {
            Ok(entries) => ListingCompletion::Applied(self.adopt(&request.key, entries)),
            Err(error) => {
                branch.error = Some(error);
                ListingCompletion::Applied(None)
            }
        }
    }

    fn adopt(&mut self, key: &[usize], entries: Arc<Vec<DirectoryEntry>>) -> Option<KeyRemap> {
        let branch = self.root.branch_mut(key)?;
        let previous = branch.entries.replace(entries.clone())?;
        let remap = KeyRemap {
            parent: key.to_vec(),
            previous,
            next: entries,
        };
        branch.children = std::mem::take(&mut branch.children)
            .into_iter()
            .filter_map(|(index, child)| Some((remap.entry(index, true)?, child)))
            .collect();
        self.selected = self.selected.take().and_then(|key| remap.key(key));
        Some(remap)
    }

    pub(crate) fn has_scratches(&self) -> bool {
        self.scratches.is_some()
    }

    pub(crate) fn toggle_scratches(&mut self) -> bool {
        if !self.has_scratches() {
            return false;
        }
        self.scratch_files.open = !self.scratch_files.open;
        if !self.scratch_files.open
            && self
                .selected()
                .is_some_and(|key| key.starts_with(SCRATCHES_KEY) && key != SCRATCHES_KEY)
        {
            self.select(SCRATCHES_KEY.to_vec());
        }
        self.scratch_files.open
    }

    pub(crate) fn set_scratches(
        &mut self,
        root: PathBuf,
        entries: Vec<DirectoryEntry>,
    ) -> Option<KeyRemap> {
        self.scratches = (!entries.is_empty()).then(|| DirectoryEntry {
            name: super::scratch::NAME.into(),
            path: root,
            is_dir: true,
        });
        if !self.has_scratches() {
            self.scratch_files.open = false;
            if self
                .selected()
                .is_some_and(|key| key.starts_with(SCRATCHES_KEY))
            {
                self.selected = None;
            }
        }
        let next = Arc::new(entries);
        let previous = self.scratch_files.entries.replace(next.clone())?;
        let remap = KeyRemap {
            parent: SCRATCHES_KEY.to_vec(),
            previous,
            next,
        };
        if let Some(key) = self.selected.take() {
            self.selected = remap
                .key(key)
                .or_else(|| self.has_scratches().then(|| SCRATCHES_KEY.to_vec()));
        }
        Some(remap)
    }

    pub(crate) fn step_selection(&mut self, forward: bool) -> Option<usize> {
        let current = self.selected().and_then(|key| self.index_for_key(key));
        let index = match current {
            Some(index) if forward => (index + 1).min(self.len() - 1),
            Some(index) => index.saturating_sub(1),
            None if forward => 0,
            None => self.len().checked_sub(1)?,
        };
        self.select(self.row(index)?.key);
        Some(index)
    }

    pub(crate) fn prune(
        &mut self,
        path: &Path,
        source: &Arc<Vec<DirectoryEntry>>,
        filtered: Arc<Vec<DirectoryEntry>>,
    ) -> Option<KeyRemap> {
        let key = self.resolve_path(path, false)?;
        let current = self.root.branch(&key)?.entries.as_ref()?;
        if !Arc::ptr_eq(current, source) || Arc::ptr_eq(source, &filtered) {
            return None;
        }
        self.adopt(&key, filtered)
    }

    pub(crate) fn listing(&self, path: &Path) -> Option<Arc<Vec<DirectoryEntry>>> {
        let key = self.resolve_path(path, false)?;
        self.root.branch(&key)?.entries.clone()
    }

    pub(crate) fn tracked_directories(&self) -> Vec<PathBuf> {
        let mut paths = Vec::new();
        self.root.collect_listings(&self.root_path, &mut paths);
        paths
    }

    pub(crate) fn directories_for_changes<'a>(
        &self,
        paths: impl IntoIterator<Item = &'a Path>,
    ) -> BTreeSet<PathBuf> {
        paths
            .into_iter()
            .map(|path| self.root_path.join(path))
            .flat_map(|path| path.parent().map(Path::to_owned).into_iter().chain([path]))
            .filter(|path| {
                self.resolve_path(path, false)
                    .and_then(|key| self.root.branch(&key))
                    .is_some_and(|branch| branch.entries.is_some() || branch.pending.is_some())
            })
            .collect()
    }

    pub(crate) fn refresh(&mut self, path: PathBuf) -> Option<ListingRequest> {
        let key = self.resolve_path(&path, false)?;
        self.request_listing(key, path)
    }

    /// Resolves only a requested visible path. It never scans unrelated subtrees.
    pub fn key_for_path(&self, path: &Path) -> Option<NodeKey> {
        if let Some(folder) = &self.scratches
            && let Some(name) = super::scratch::relative(&folder.path, path)
        {
            if !self.scratch_files.open {
                return None;
            }
            let index = entry_index(
                self.scratch_files.entries.as_ref()?,
                name.as_os_str(),
                false,
            )?;
            return Some(vec![SCRATCHES_KEY[0], index]);
        }
        self.resolve_path(path, true).filter(|key| !key.is_empty())
    }

    fn resolve_path(&self, path: &Path, visible: bool) -> Option<NodeKey> {
        let relative = path.strip_prefix(&self.root_path).ok()?;
        let mut branch = &self.root;
        let mut key = Vec::new();
        let mut parts = relative.components().peekable();
        while let Some(part) = parts.next() {
            let entries = branch.entries.as_ref()?;
            let index = entry_index(entries, part.as_os_str(), true)
                .or_else(|| entry_index(entries, part.as_os_str(), false))?;
            key.push(index);
            if parts.peek().is_some() {
                branch = branch.children.get(&index)?;
                if visible && !branch.open {
                    return None;
                }
            }
        }
        Some(key)
    }
    pub fn is_loaded(&self, key: &[usize]) -> bool {
        self.root
            .branch(key)
            .is_some_and(|branch| branch.entries.is_some())
    }
    pub fn is_expanded(&self, key: &[usize]) -> bool {
        if key == SCRATCHES_KEY {
            return self.scratch_files.open;
        }
        self.root.branch(key).is_some_and(|branch| branch.open)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FileTint {
    TypeScript,
    Tsx,
    JavaScript,
    Json,
    Default,
}
pub fn file_glyph(path: &Path) -> (&'static str, FileTint) {
    match tempest_syntax::language_for_path(path).map(|language| language.id) {
        Some("typescript") => ("icons/file-code.svg", FileTint::TypeScript),
        Some("tsx") => ("icons/file-code.svg", FileTint::Tsx),
        Some("javascript") => ("icons/file-code.svg", FileTint::JavaScript),
        Some(id) if tempest_syntax::is_json_family(id) => ("icons/file-braces.svg", FileTint::Json),
        _ => ("icons/file-text.svg", FileTint::Default),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "profiles the downloaded TypeScript fixture"]
    fn profile_ignore_matcher_on_the_large_fixture() {
        use std::{
            sync::Barrier,
            thread,
            time::{Duration, Instant},
        };
        use tempest_project::{IgnoreMatcher, list_dir};

        let root = PathBuf::from(
            std::env::var_os("TEMPEST_LARGE_FIXTURE").expect("set TEMPEST_LARGE_FIXTURE"),
        );
        let ms = |duration: Duration| duration.as_secs_f64() * 1_000.;
        let walk = || {
            let start = Instant::now();
            let matcher = IgnoreMatcher::new(&root, false).unwrap();
            (matcher, ms(start.elapsed()))
        };
        let start_together = Barrier::new(3);
        let (matcher, first_ms, concurrent_ms, root_listing_ms) = thread::scope(|scope| {
            let concurrent = scope.spawn(|| {
                start_together.wait();
                walk().1
            });
            let root_listing = scope.spawn(|| {
                start_together.wait();
                let start = Instant::now();
                let entries = list_dir(&root).unwrap();
                let elapsed = ms(start.elapsed());
                assert!(!entries.is_empty());
                elapsed
            });
            start_together.wait();
            let (matcher, first_ms) = walk();
            (
                matcher,
                first_ms,
                concurrent.join().unwrap(),
                root_listing.join().unwrap(),
            )
        });
        let mut walks = vec![first_ms];
        walks.extend((0..4).map(|_| walk().1));

        let reference = Path::new("tests/baselines/reference");
        let start = Instant::now();
        let entries = list_dir(root.join(reference)).unwrap();
        let listing = start.elapsed();
        let listed = entries.len();
        assert_eq!(listed, 46_651);
        let entries = Arc::new(entries);
        let start = Instant::now();
        let entries = filter_entries(entries, reference, &matcher);
        let filtering = start.elapsed();

        eprintln!("matcher walks in ms (first concurrent, then four serial): {walks:?}");
        eprintln!("second concurrent matcher: {concurrent_ms:.3} ms");
        eprintln!("concurrent root listing: {root_listing_ms:.3} ms");
        eprintln!(
            "parallelism: {}",
            std::thread::available_parallelism().unwrap()
        );
        eprintln!(
            "reference listing ({listed} entries, {} kept): {:.3} ms listing, {:.3} ms filtering, {:.3} ms total",
            entries.len(),
            ms(listing),
            ms(filtering),
            ms(listing + filtering),
        );
    }

    fn entry(name: &str, dir: bool) -> DirectoryEntry {
        DirectoryEntry {
            name: name.into(),
            path: Path::new("/project").join(name),
            is_dir: dir,
        }
    }
    fn loaded() -> TreeState {
        let mut s = TreeState::new("/project".into());
        let request = s.request_root().unwrap();
        s.complete(
            &request,
            Ok(Arc::new(vec![entry("src", true), entry("a.ts", false)])),
        );
        s
    }
    #[test]
    fn expanding_a_node_requests_exactly_one_listing() {
        let mut s = TreeState::new("/project".into());
        let root = s.request_root().unwrap();
        assert!(s.request_root().is_none());
        s.complete(&root, Ok(Arc::new(vec![entry("src", true)])));
        let request = s.toggle(&[0]).unwrap();
        assert_eq!(request.path, Path::new("/project/src"));
        assert!(s.row(0).unwrap().pending);
        assert!(s.toggle(&[0]).is_none());
        assert!(s.toggle(&[0]).is_none());
        s.complete(&request, Ok(Arc::new(vec![entry("child.ts", false)])));
        assert_eq!(s.len(), 2);
        assert!(!s.row(0).unwrap().pending);
        assert!(s.toggle(&[0]).is_none());
        assert_eq!(s.len(), 1);
        assert!(s.toggle(&[0]).is_none());
        assert_eq!(s.len(), 2);
    }
    #[test]
    fn collapsed_branches_keep_children_and_visible_indices_stay_ordered() {
        let mut s = loaded();
        let request = s.toggle(&[0]).unwrap();
        s.complete(
            &request,
            Ok(Arc::new(vec![entry("nested", true), entry("b.ts", false)])),
        );
        let request = s.toggle(&[0, 0]).unwrap();
        s.complete(&request, Ok(Arc::new(vec![entry("c.ts", false)])));
        assert_eq!(
            (0..s.len())
                .map(|i| s.row(i).unwrap().entry.name.clone())
                .collect::<Vec<_>>(),
            ["src", "nested", "c.ts", "b.ts", "a.ts"].map(std::ffi::OsString::from)
        );
        assert_eq!(s.row(2).unwrap().depth, 2);
        assert_eq!(s.row(3).unwrap().key, [0, 1]);
        s.toggle(&[0]);
        assert_eq!(s.len(), 2);
        s.toggle(&[0]);
        assert_eq!(s.len(), 5);
        s.select(vec![0, 1]);
        assert_eq!(s.selected(), Some([0, 1].as_slice()));
    }
    #[test]
    fn visible_keys_round_trip_across_expanded_siblings() {
        let mut state = TreeState::new("/project".into());
        let root = state.request_root().unwrap();
        state.complete(
            &root,
            Ok(Arc::new(vec![
                entry("one", true),
                entry("two", true),
                entry("last.ts", false),
            ])),
        );
        for key in [vec![0], vec![1]] {
            let request = state.toggle(&key).unwrap();
            state.complete(&request, Ok(Arc::new(vec![entry("child.ts", false)])));
        }
        for i in 0..state.len() {
            let key = state.row(i).unwrap().key;
            assert_eq!(state.index_for_key(&key), Some(i));
        }
        assert_eq!(state.row(3).unwrap().key, [1, 0]);
        state.toggle(&[0]);
        assert_eq!(state.index_for_key(&[1, 0]), Some(2));
        assert_eq!(state.index_for_key(&[0, 0]), None);
        assert_eq!(
            state.key_for_path(Path::new("/project/two/child.ts")),
            Some(vec![1, 0])
        );
    }
    #[test]
    fn a_large_listing_is_adopted_without_copying_its_entries() {
        let mut s = TreeState::new("/project".into());
        let root = s.request_root().unwrap();
        let entries = Arc::new(
            (0..100_000)
                .map(|i| entry(&format!("file-{i}.ts"), false))
                .collect(),
        );
        s.complete(&root, Ok(Arc::clone(&entries)));
        assert!(Arc::ptr_eq(s.root.entries.as_ref().unwrap(), &entries));
        assert_eq!(s.len(), 100_000);
        assert_eq!(s.row(99_999).unwrap().entry.name, "file-99999.ts");
    }
    #[test]
    fn failed_listing_is_not_an_empty_success_and_can_be_retried() {
        let mut s = loaded();
        let r = s.toggle(&[0]).unwrap();
        s.complete(&r, Err("Permission denied".into()));
        assert!(!s.row(0).unwrap().pending);
        s.toggle(&[0]);
        assert!(s.toggle(&[0]).is_some());
    }

    #[test]
    fn ignored_entries_are_filtered_before_adoption() {
        use std::fs;
        use tempest_project::list_dir;

        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        fs::write(root.join(".gitignore"), "*.log\nbuild/\n").unwrap();
        for name in [".git", "build", "node_modules", "src"] {
            fs::create_dir(root.join(name)).unwrap();
        }
        for name in [
            "trace.log",
            "keep.ts",
            "src/trace.log",
            "src/nested.ts",
            "src/keep.ts",
        ] {
            fs::write(root.join(name), "").unwrap();
        }
        fs::write(root.join("src/.gitignore"), "nested.ts\n").unwrap();
        let matcher = IgnoreMatcher::new(root, false).unwrap();
        for (relative, expected) in [
            ("", &["src", ".gitignore", "keep.ts"][..]),
            ("src", &[".gitignore", "keep.ts"][..]),
        ] {
            let entries = Arc::new(list_dir(root.join(relative)).unwrap());
            let kept = filter_entries(entries, Path::new(relative), &matcher);
            let kept: Vec<_> = kept
                .iter()
                .map(|entry| entry.name.to_str().unwrap())
                .collect();
            assert_eq!(kept, expected);
        }
    }

    fn with_loaded_src() -> TreeState {
        let mut state = loaded();
        let request = state.toggle(&[0]).unwrap();
        let child = DirectoryEntry {
            path: "/project/src/child.ts".into(),
            ..entry("child.ts", false)
        };
        state.complete(&request, Ok(Arc::new(vec![child])));
        state.select(vec![0, 0]);
        state
    }

    #[test]
    fn a_relisting_keeps_expansion_and_selection_by_name() {
        let mut state = with_loaded_src();
        let request = state.refresh("/project".into()).unwrap();
        let result = state.complete(
            &request,
            Ok(Arc::new(vec![
                entry("new", true),
                entry("src", true),
                entry("a.ts", false),
            ])),
        );
        assert!(state.is_expanded(&[1]));
        let selected = state.selected().unwrap();
        assert_eq!(
            state.row_for_key(selected).unwrap().path,
            Path::new("/project/src/child.ts")
        );
        let ListingCompletion::Applied(Some(remap)) = result else {
            panic!("expected a remap")
        };
        assert_eq!(remap.key(vec![0, 0]), Some(vec![1, 0]));
    }

    #[test]
    fn a_vanished_branch_is_dropped_and_its_selection_cleared() {
        let mut state = with_loaded_src();
        let request = state.refresh("/project".into()).unwrap();
        let result = state.complete(&request, Ok(Arc::new(vec![entry("a.ts", false)])));
        assert!(!state.is_loaded(&[0]));
        assert!(state.selected().is_none());
        assert_eq!(state.len(), 1);
        let ListingCompletion::Applied(Some(remap)) = result else {
            panic!("expected a remap")
        };
        assert!(remap.key(vec![0, 0]).is_none());
    }

    #[test]
    fn a_listing_for_a_moved_key_is_dropped_and_requested_again() {
        let mut state = loaded();
        let old = state.toggle(&[0]).unwrap();
        let root = state.refresh("/project".into()).unwrap();
        state.complete(
            &root,
            Ok(Arc::new(vec![entry("new", true), entry("src", true)])),
        );
        let ListingCompletion::Retry(retry) = state.complete(&old, Ok(Arc::new(vec![]))) else {
            panic!("expected to retry at the moved key");
        };
        assert_eq!(retry.path, old.path);
        assert_eq!(retry.key, [1]);
        assert!(!state.is_loaded(&[0]));
        assert!(!state.is_loaded(&[1]));
        state.complete(&retry, Ok(Arc::new(vec![])));
        assert!(state.is_loaded(&[1]));
    }

    #[test]
    fn newer_refreshes_reject_old_listings_and_prunes() {
        let mut state = loaded();
        let path = Path::new("/project");
        let source = state.listing(path).unwrap();
        let old = state.refresh(path.into()).unwrap();
        let new = state.refresh(path.into()).unwrap();
        assert!(matches!(
            state.complete(&old, Ok(Arc::new(vec![]))),
            ListingCompletion::Stale
        ));
        state.complete(&new, Ok(Arc::new(vec![entry("new.ts", false)])));
        assert!(state.prune(path, &source, Arc::new(vec![])).is_none());
        assert_eq!(state.row(0).unwrap().entry.name, "new.ts");
    }

    #[test]
    fn changes_map_to_each_loaded_directory_once() {
        let mut state = with_loaded_src();
        state.toggle(&[0]); // A collapsed directory still has a cached listing.
        let changes = ["src", "src/child.ts", "src/child.ts", "unloaded/file.ts"];
        assert_eq!(
            state.directories_for_changes(changes.into_iter().map(Path::new)),
            [PathBuf::from("/project"), PathBuf::from("/project/src")]
                .into_iter()
                .collect()
        );
    }

    #[test]
    fn file_glyph_and_tint_for_each_supported_language_and_default() {
        for (ext, tint, glyph) in [
            ("ts", FileTint::TypeScript, "file-code"),
            ("mts", FileTint::TypeScript, "file-code"),
            ("cts", FileTint::TypeScript, "file-code"),
            ("tsx", FileTint::Tsx, "file-code"),
            ("js", FileTint::JavaScript, "file-code"),
            ("jsx", FileTint::JavaScript, "file-code"),
            ("mjs", FileTint::JavaScript, "file-code"),
            ("cjs", FileTint::JavaScript, "file-code"),
            ("json", FileTint::Json, "file-braces"),
            ("txt", FileTint::Default, "file-text"),
        ] {
            assert_eq!(
                file_glyph(Path::new(&format!("name.{ext}"))),
                (format!("icons/{glyph}.svg").as_str(), tint)
            );
        }
    }

    #[test]
    fn json_dialect_files_use_the_braces_glyph() {
        for path in [
            "data.jsonc",
            "data.json5",
            "tsconfig.app.json",
            ".vscode/tasks.json",
            ".babelrc",
        ] {
            assert_eq!(
                file_glyph(Path::new(path)),
                ("icons/file-braces.svg", FileTint::Json),
                "{path}"
            );
        }
    }

    #[test]
    fn scratches_follow_expanded_project_rows_and_selection_crosses_the_boundary() {
        let mut state = loaded();
        let request = state.toggle(&[0]).unwrap();
        state.complete(&request, Ok(Arc::new(vec![entry("nested.ts", false)])));
        let root = PathBuf::from("/scratches");
        let first = root.join("a.txt");
        assert_eq!(state.len(), 3);
        assert_eq!(state.index_for_key(SCRATCHES_KEY), None);

        state.set_scratches(
            root.clone(),
            vec![DirectoryEntry {
                name: "a.txt".into(),
                path: first.clone(),
                is_dir: false,
            }],
        );
        assert_eq!(state.len(), 4);
        assert_eq!(state.index_for_key(SCRATCHES_KEY), Some(3));
        let folder = state.row(3).unwrap();
        assert_eq!(folder.entry.name, "Scratches");
        assert_eq!(folder.depth, 0);
        assert!(!folder.expanded);
        assert!(state.row(4).is_none());
        assert!(state.key_for_path(&first).is_none());

        state.select(vec![1]);
        assert_eq!(state.step_selection(true), Some(3));
        assert_eq!(state.selected(), Some(SCRATCHES_KEY));
        assert!(state.toggle_scratches());
        let key = state.key_for_path(&first).unwrap();
        assert_eq!(state.len(), 5);
        assert_eq!(state.index_for_key(&key), Some(4));
        assert_eq!(state.row(4).unwrap().depth, 1);
        assert_eq!(state.step_selection(true), Some(4));
        assert_eq!(state.selected(), Some(key.as_slice()));
        let request = state.refresh("/project".into()).unwrap();
        state.complete(
            &request,
            Ok(Arc::new(vec![
                entry("src", true),
                entry("a.ts", false),
                entry("b.ts", false),
            ])),
        );
        assert_eq!(state.selected(), Some(key.as_slice()));
        assert_eq!(state.index_for_key(&key), Some(5));
        assert_eq!(state.step_selection(false), Some(4));
        assert_eq!(state.step_selection(false), Some(3));
        assert_eq!(state.selected(), Some([2].as_slice()));

        state.select(key);
        assert!(!state.toggle_scratches());
        assert_eq!(state.selected(), Some(SCRATCHES_KEY));
        state.set_scratches(root, Vec::new());
        assert_eq!(state.len(), 4);
        assert!(state.row(4).is_none());
        assert!(state.selected().is_none());
    }
}

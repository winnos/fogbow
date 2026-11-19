//! Lazy tree state. Directory vectors are adopted as one shared allocation;
//! only expanded branches are indexed, never every entry in a large directory.
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
};
use tempest_project::DirectoryEntry;

pub type NodeKey = Vec<usize>;
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListingRequest {
    pub key: NodeKey,
    pub path: PathBuf,
}
#[derive(Default)]
struct Branch {
    open: bool,
    pending: bool,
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
            pending: child.is_some_and(|child| child.pending),
        })
    }
    fn branch_mut(&mut self, key: &[usize]) -> Option<&mut Branch> {
        match key.split_first() {
            Some((index, rest)) => self.children.get_mut(index)?.branch_mut(rest),
            None => Some(self),
        }
    }
}
pub struct TreeRow<'a> {
    pub key: NodeKey,
    pub entry: &'a DirectoryEntry,
    pub depth: usize,
    pub expanded: bool,
    pub pending: bool,
}
pub struct TreeState {
    root_path: PathBuf,
    root: Branch,
    selected: Option<NodeKey>,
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
        }
    }
    pub fn request_root(&mut self) -> Option<ListingRequest> {
        if self.root.pending || self.root.entries.is_some() {
            return None;
        }
        self.root.pending = true;
        Some(ListingRequest {
            key: vec![],
            path: self.root_path.clone(),
        })
    }
    pub fn root_loaded(&self) -> bool {
        self.root.entries.is_some()
    }
    pub fn root_error(&self) -> Option<&str> {
        self.root.error.as_deref()
    }
    pub fn len(&self) -> usize {
        self.root.visible_len()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn row(&self, index: usize) -> Option<TreeRow<'_>> {
        self.root.at(index, &mut vec![])
    }
    pub fn selected(&self) -> Option<&[usize]> {
        self.selected.as_deref()
    }
    pub fn select(&mut self, key: NodeKey) {
        self.selected = Some(key);
    }
    pub fn index_for_key(&self, key: &[usize]) -> Option<usize> {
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
        if !branch.open || branch.pending || branch.entries.is_some() {
            return None;
        }
        branch.pending = true;
        branch.error = None;
        Some(ListingRequest {
            key: key.to_vec(),
            path,
        })
    }
    pub fn complete(
        &mut self,
        request: &ListingRequest,
        result: Result<Arc<Vec<DirectoryEntry>>, String>,
    ) {
        let Some(branch) = self.root.branch_mut(&request.key) else {
            return;
        };
        branch.pending = false;
        match result {
            Ok(entries) => {
                branch.entries = Some(entries);
                branch.error = None;
            }
            Err(error) => branch.error = Some(error),
        }
    }
    /// Resolves only a requested visible path. It never scans unrelated subtrees.
    pub fn key_for_path(&self, path: &Path) -> Option<NodeKey> {
        let relative = path.strip_prefix(&self.root_path).ok()?;
        let mut branch = &self.root;
        let mut key = Vec::new();
        let mut parts = relative.components().peekable();
        while let Some(part) = parts.next() {
            let index = branch
                .entries
                .as_ref()?
                .iter()
                .position(|entry| entry.name == part.as_os_str())?;
            key.push(index);
            if parts.peek().is_some() {
                branch = branch.children.get(&index)?;
                if !branch.open {
                    return None;
                }
            }
        }
        (!key.is_empty()).then_some(key)
    }
    pub fn is_loaded(&self, key: &[usize]) -> bool {
        let mut branch = &self.root;
        for index in key {
            let Some(child) = branch.children.get(index) else {
                return false;
            };
            branch = child;
        }
        branch.entries.is_some()
    }
    pub fn is_expanded(&self, key: &[usize]) -> bool {
        let mut branch = &self.root;
        for index in key {
            let Some(child) = branch.children.get(index) else {
                return false;
            };
            branch = child;
        }
        branch.open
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
        Some("json") => ("icons/file-braces.svg", FileTint::Json),
        _ => ("icons/file-text.svg", FileTint::Default),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
}

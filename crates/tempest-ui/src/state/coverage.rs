//! Project coverage, folder totals, and cached freshness for open documents.
use std::{
    collections::{BTreeMap, btree_map::Entry},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

use tempest_test::{Coverage, FileCoverage, RunnerKind, Scope};

use super::documents::DocumentId;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileStamp {
    modified: SystemTime,
    len: u64,
}

impl FileStamp {
    fn read(path: &Path) -> Option<Self> {
        let metadata = fs::metadata(path).ok()?;
        Some(Self {
            modified: metadata.modified().ok()?,
            len: metadata.len(),
        })
    }
}

pub struct FileEntry {
    pub coverage: FileCoverage,
    pub lines_total: usize,
    pub lines_covered: usize,
    pub branches_total: usize,
    pub branches_taken: usize,
    pub stamp: Option<FileStamp>,
}

impl FileEntry {
    fn new(coverage: FileCoverage, started_at: SystemTime) -> Self {
        Self {
            lines_total: coverage.lines.len(),
            lines_covered: coverage.lines.iter().filter(|line| line.hits > 0).count(),
            branches_total: coverage.branches.len(),
            branches_taken: coverage
                .branches
                .iter()
                .filter(|branch| branch.hits.is_some_and(|hits| hits > 0))
                .count(),
            stamp: FileStamp::read(&coverage.path).filter(|stamp| stamp.modified <= started_at),
            coverage,
        }
    }

    pub fn totals(&self) -> Totals {
        Totals {
            lines_total: self.lines_total,
            lines_covered: self.lines_covered,
            branches_total: self.branches_total,
            branches_taken: self.branches_taken,
        }
    }

    pub(crate) fn changed_on_disk(&self, opened_mtime: SystemTime) -> bool {
        let current = FileStamp::read(&self.coverage.path);
        current != self.stamp || current.is_none_or(|stamp| stamp.modified != opened_mtime)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    pub lines_total: usize,
    pub lines_covered: usize,
    pub branches_total: usize,
    pub branches_taken: usize,
}

impl Totals {
    fn add(&mut self, other: Self) {
        self.lines_total += other.lines_total;
        self.lines_covered += other.lines_covered;
        self.branches_total += other.branches_total;
        self.branches_taken += other.branches_taken;
    }

    pub fn line_percent(self) -> Option<f64> {
        (self.lines_total != 0).then(|| self.lines_covered as f64 / self.lines_total as f64 * 100.)
    }

    pub fn branch_percent(self) -> Option<f64> {
        (self.branches_total != 0)
            .then(|| self.branches_taken as f64 / self.branches_total as f64 * 100.)
    }
}

#[derive(Default)]
pub struct FolderEntry {
    pub totals: Totals,
    pub folders: BTreeMap<String, FolderEntry>,
    pub files: Vec<PathBuf>,
}

impl FolderEntry {
    fn insert(&mut self, relative: &Path, file: &FileEntry) {
        let totals = file.totals();
        self.totals.add(totals);
        let mut folder = self;
        if let Some(parent) = relative.parent() {
            for component in parent.components() {
                let name = component.as_os_str().to_string_lossy().into_owned();
                folder = folder.folders.entry(name).or_default();
                folder.totals.add(totals);
            }
        }
        folder.files.push(file.coverage.path.clone());
    }
}

/// A report as prepared by the runner worker at the coverage event.
pub struct CoverageResult {
    root: PathBuf,
    incomplete: bool,
    files: BTreeMap<PathBuf, Arc<FileEntry>>,
    folders: FolderEntry,
}

impl CoverageResult {
    pub fn collect(root: &Path, coverage: Coverage) -> Self {
        Self::collect_for_run(root, coverage, SystemTime::now())
    }

    pub(crate) fn collect_for_run(root: &Path, coverage: Coverage, started_at: SystemTime) -> Self {
        let root = root.canonicalize().unwrap_or_else(|_| root.to_owned());
        let files: BTreeMap<_, _> = coverage
            .files
            .into_iter()
            .filter(|file| file.path.starts_with(&root))
            .map(|file| {
                (
                    file.path.clone(),
                    Arc::new(FileEntry::new(file, started_at)),
                )
            })
            .collect();
        let mut folders = FolderEntry::default();
        for (path, file) in &files {
            folders.insert(
                path.strip_prefix(&root).expect("project coverage path"),
                file,
            );
        }
        Self {
            root,
            incomplete: !coverage.complete,
            files,
            folders,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DocumentStamp {
    pub id: DocumentId,
    pub version: u64,
    pub modified: SystemTime,
}

#[derive(Default)]
pub struct CoverageState {
    pub epoch: u64,
    pub scope_label: String,
    pub runner: Option<RunnerKind>,
    pub incomplete: bool,
    pub running: bool,
    pub files: BTreeMap<PathBuf, Arc<FileEntry>>,
    pub folders: FolderEntry,
    // None means the worker is still comparing the document's disk stamp.
    stale: BTreeMap<PathBuf, (DocumentStamp, Option<bool>)>,
}

impl CoverageState {
    pub fn replace(&mut self, result: CoverageResult, runner: RunnerKind, scope: &Scope) {
        self.scope_label = match scope {
            Scope::All => "All tests".into(),
            Scope::File(file) => relative_label(&result.root, file),
            Scope::Test { file, names } => format!(
                "{} · {}",
                relative_label(&result.root, file),
                names.join(" › ")
            ),
            Scope::Failed(_) | Scope::PlaywrightFailed(_) => "Selected tests".into(),
        };
        self.runner = Some(runner);
        self.incomplete = result.incomplete;
        self.running = false;
        self.epoch = self.epoch.wrapping_add(1);
        self.files = result.files;
        self.folders = result.folders;
        self.stale.clear();
    }

    pub fn clear(&mut self) {
        *self = Self {
            epoch: self.epoch.wrapping_add(1),
            ..Self::default()
        };
    }

    pub(crate) fn begin_check(
        &mut self,
        path: &Path,
        document: DocumentStamp,
    ) -> Option<Arc<FileEntry>> {
        let entry = self.files.get(path)?;
        if self
            .stale
            .get(path)
            .is_some_and(|(old, _)| *old == document)
        {
            return None;
        }
        self.stale.insert(path.to_owned(), (document, None));
        Some(entry.clone())
    }

    pub(crate) fn finish_check(
        &mut self,
        epoch: u64,
        path: PathBuf,
        document: DocumentStamp,
        stale: bool,
    ) {
        if self.epoch == epoch
            && let Entry::Occupied(mut entry) = self.stale.entry(path)
            && entry.get().0 == document
        {
            entry.get_mut().1 = Some(stale);
        }
    }

    pub(crate) fn is_stale(&self, path: &Path, dirty: bool, document: DocumentStamp) -> bool {
        dirty || self.stale.get(path) != Some(&(document, Some(false)))
    }
}

fn relative_label(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .ok()
        .map(Path::as_os_str)
        .or_else(|| path.file_name())
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempest_test::{BranchHits, LineHits};

    fn file(path: PathBuf, hits: &[u64]) -> FileCoverage {
        FileCoverage {
            path,
            lines: hits
                .iter()
                .enumerate()
                .map(|(i, &hits)| LineHits {
                    line: u32::try_from(i).unwrap() + 1,
                    hits,
                })
                .collect(),
            branches: Vec::new(),
        }
    }

    fn result(files: &[(&str, &[u64])]) -> CoverageResult {
        let root = Path::new("/coverage-project");
        CoverageResult::collect(
            root,
            Coverage {
                files: files
                    .iter()
                    .map(|(path, hits)| file(root.join(path), hits))
                    .collect(),
                complete: true,
            },
        )
    }

    #[test]
    fn line_percent_counts_partial_lines_as_covered() {
        let mut report = file("/coverage-project/a.js".into(), &[4, 0]);
        report.branches = vec![
            BranchHits {
                line: 1,
                block: 0,
                branch: 0,
                hits: Some(2),
            },
            BranchHits {
                line: 1,
                block: 0,
                branch: 1,
                hits: Some(0),
            },
        ];
        assert_eq!(report.line_state(1), Some(tempest_test::LineState::Partial));
        let totals = FileEntry::new(report, SystemTime::now()).totals();
        assert_eq!(totals.line_percent(), Some(50.0));
        assert_eq!(totals.branch_percent(), Some(50.0));
    }

    #[test]
    fn folder_percent_is_weighted_by_line_totals() {
        let result = result(&[("src/a.js", &[1]), ("src/deep/b.js", &[0, 0, 0])]);
        let src = &result.folders.folders["src"];
        assert_eq!(src.totals.line_percent(), Some(25.0));
        assert_eq!(src.folders["deep"].totals.line_percent(), Some(0.0));
        assert_eq!(result.folders.totals, src.totals);
    }

    #[test]
    fn a_file_without_branches_has_no_branch_percent() {
        let result = result(&[("a.js", &[1, 0])]);
        assert_eq!(
            result
                .files
                .values()
                .next()
                .unwrap()
                .totals()
                .branch_percent(),
            None
        );
    }

    #[test]
    fn a_dirty_document_or_a_changed_stamp_is_stale() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let path = root.join("a.js");
        fs::write(&path, "before").unwrap();
        let result = CoverageResult::collect(
            &root,
            Coverage {
                files: vec![file(path.clone(), &[1])],
                complete: true,
            },
        );
        let mut state = CoverageState::default();
        state.replace(result, RunnerKind::Jest, &Scope::All);
        let doc = DocumentStamp {
            id: 0,
            version: 1,
            modified: fs::metadata(&path).unwrap().modified().unwrap(),
        };
        let entry = state.begin_check(&path, doc).unwrap();
        assert!(!entry.changed_on_disk(doc.modified));
        state.finish_check(state.epoch, path.clone(), doc, false);
        assert!(!state.is_stale(&path, false, doc));
        assert!(state.is_stale(&path, true, doc));

        fs::write(&path, "after with a different length").unwrap();
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(doc.modified)
            .unwrap();
        assert!(entry.changed_on_disk(doc.modified));
    }

    #[test]
    fn replacing_coverage_bumps_the_epoch() {
        let mut state = CoverageState::default();
        let initial = state.epoch;
        state.replace(result(&[("a.js", &[1])]), RunnerKind::Jest, &Scope::All);
        state.replace(result(&[("b.js", &[0])]), RunnerKind::Mocha, &Scope::All);
        assert_eq!(state.epoch, initial + 2);
        assert_eq!(state.runner, Some(RunnerKind::Mocha));
        assert_eq!(
            state
                .files
                .keys()
                .map(|p| p.file_name().unwrap())
                .collect::<Vec<_>>(),
            ["b.js"]
        );
    }

    #[test]
    fn clear_removes_every_file() {
        let mut state = CoverageState::default();
        state.replace(result(&[("src/a.js", &[1])]), RunnerKind::Jest, &Scope::All);
        let epoch = state.epoch;
        state.clear();
        assert!(state.files.is_empty());
        assert!(state.folders.folders.is_empty());
        assert_eq!(state.epoch, epoch + 1);
    }

    #[test]
    fn the_tree_keeps_sorted_folders_before_sorted_files() {
        let result = result(&[
            ("z/a.js", &[1]),
            ("aa.js", &[1]),
            ("a/b.js", &[1]),
            ("zz.js", &[1]),
        ]);
        let folders = result.folders.folders.keys().map(String::as_str);
        let files = result
            .folders
            .files
            .iter()
            .map(|path| path.file_name().unwrap().to_str().unwrap());
        assert_eq!(
            folders.chain(files).collect::<Vec<_>>(),
            ["a", "z", "aa.js", "zz.js"]
        );
    }

    #[test]
    fn an_empty_report_replaces_the_previous_rows_and_has_no_percent() {
        let mut state = CoverageState::default();
        state.replace(result(&[("src/a.js", &[1])]), RunnerKind::Jest, &Scope::All);
        state.replace(result(&[]), RunnerKind::Jest, &Scope::All);
        assert!(state.files.is_empty());
        assert!(state.folders.folders.is_empty());
        assert!(state.folders.files.is_empty());
        assert_eq!(state.folders.totals.line_percent(), None);
        assert_eq!(state.folders.totals.branch_percent(), None);
    }

    #[test]
    fn a_symlinked_root_keeps_project_files_with_relative_folders() {
        let temp = tempfile::tempdir().unwrap();
        let real = temp.path().canonicalize().unwrap().join("project");
        fs::create_dir_all(real.join("src")).unwrap();
        let alias = temp.path().join("alias");
        std::os::unix::fs::symlink(&real, &alias).unwrap();
        // The runner reports canonical paths; the project may be opened through the alias.
        let result = CoverageResult::collect(
            &alias,
            Coverage {
                files: vec![
                    file(real.join("src/a.js"), &[1, 0]),
                    file(temp.path().canonicalize().unwrap().join("outside.js"), &[1]),
                ],
                complete: true,
            },
        );
        assert_eq!(
            result.files.keys().collect::<Vec<_>>(),
            [&real.join("src/a.js")]
        );
        assert_eq!(result.folders.folders.keys().collect::<Vec<_>>(), ["src"]);
        let mut state = CoverageState::default();
        state.replace(
            result,
            RunnerKind::Jest,
            &Scope::File(real.join("src/a.js")),
        );
        assert_eq!(state.scope_label, "src/a.js");
    }
}

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};

use tempest_test::{
    Failure, NodeKind, RunnerKind, Scope, Status, TestEvent, TestNode, TestTree, TreeNode,
};

use super::virtual_tree::{Key, Node, VirtualTree};

const MAX_DEBUG_SOURCE_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    Root,
    File,
    Suite,
    Test,
}

pub struct ResultRow {
    pub name: String,
    pub kind: RowKind,
    pub status: Status,
    pub duration_ms: Option<u64>,
    pub line: Option<u32>,
    indices: Vec<usize>,
}

#[derive(Debug, Default, PartialEq)]
pub struct OutputView {
    pub failures: Vec<Failure>,
    pub console: String,
}

pub fn format_duration(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms} ms")
    } else {
        format!("{:.2} s", ms as f64 / 1000.)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct LastRun {
    pub package_dir: PathBuf,
    pub scope: Scope,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GutterTest {
    pub row: usize,
    pub chain: Vec<String>,
    pub kind: NodeKind,
    pub dynamic: bool,
    pub status: Status,
}

#[derive(Default)]
struct Listing {
    version: u64,
    nodes: Arc<[TestNode]>,
    rows: Vec<GutterTest>,
}

#[derive(Clone)]
struct FailureOwner {
    package_dir: PathBuf,
    runner: RunnerKind,
}

#[derive(Default)]
pub struct TestRuns {
    pub tree: TestTree,
    pub last: Option<LastRun>,
    pub running: bool,
    pub error: Option<String>,
    listings: HashMap<PathBuf, Listing>,
    epoch: u64,
    pub rows: VirtualTree<ResultRow>,
    rows_dirty: bool,
    known_branches: BTreeSet<Key>,
    run_output: Vec<u8>,
    file_output: HashMap<PathBuf, Vec<u8>>,
    invocation_files: Vec<PathBuf>,
    failure_owners: BTreeMap<PathBuf, BTreeMap<Vec<String>, FailureOwner>>,
    jest_all: bool,
    query: String,
    filtered_rows: Option<VirtualTree<ResultRow>>,
}

impl TestRuns {
    pub fn expect_listing(&mut self, file: &Path, version: u64) {
        self.listings.entry(file.to_owned()).or_default().version = version;
    }

    pub fn set_listed(&mut self, file: &Path, version: u64, nodes: Vec<TestNode>) -> bool {
        let Some(listing) = self
            .listings
            .get_mut(file)
            .filter(|entry| entry.version == version)
        else {
            return false;
        };
        if !listing.nodes.is_empty() || !nodes.is_empty() {
            self.tree.set_listed(file, &nodes);
            if let Some(result) = self.tree.file(file)
                && let Some(owners) = self.failure_owners.get_mut(file)
            {
                owners.retain(|names, _| {
                    names.is_empty() || has_failed_node(&result.children, names)
                });
                if owners.is_empty() {
                    self.failure_owners.remove(file);
                }
            }
            self.rows_dirty = true;
        }
        listing.rows.clear();
        gutter_rows(&nodes, &mut Vec::new(), &mut listing.rows);
        listing.rows.sort_by_key(|test| test.row);
        listing.nodes = nodes.into();
        true
    }

    pub fn gutter_tests(&self, file: &Path) -> Vec<GutterTest> {
        self.listings.get(file).map_or_else(Vec::new, |listing| {
            listing
                .rows
                .iter()
                .cloned()
                .map(|mut test| {
                    test.status = self.gutter_status(file, &test);
                    test
                })
                .collect()
        })
    }

    pub fn gutter_tests_on_row(&self, file: &Path, row: usize) -> &[GutterTest] {
        let Some(listing) = self.listings.get(file) else {
            return &[];
        };
        let first = listing.rows.partition_point(|test| test.row < row);
        let rest = &listing.rows[first..];
        &rest[..rest.partition_point(|test| test.row == row)]
    }

    pub fn gutter_status(&self, file: &Path, test: &GutterTest) -> Status {
        let Some((name, parents)) = test.chain.split_last() else {
            return test.status;
        };
        let node = self.tree.file(file).and_then(|file| {
            let find = |nodes: &'_ [TreeNode], name: &str, kind| {
                nodes
                    .iter()
                    .position(|node| node.name == name && node.kind == kind)
            };
            let mut nodes = file.children.as_slice();
            for parent in parents {
                let index = find(nodes, parent, NodeKind::Suite)?;
                nodes = &nodes[index].children;
            }
            find(nodes, name, test.kind).map(|index| &nodes[index])
        });
        node.map(|node| node.status)
            .filter(|status| *status != Status::Unknown)
            .unwrap_or(test.status)
    }

    pub fn scope_for(&self, file: &Path, chain: &[String], line: Option<u32>) -> Scope {
        let Some(listing) = self.listings.get(file) else {
            return Scope::File(file.to_owned());
        };
        Self::scope_for_nodes(file, chain, line, &listing.nodes)
    }

    pub(crate) fn listed_nodes(&self, file: &Path) -> Option<Arc<[TestNode]>> {
        self.listings.get(file).map(|listing| listing.nodes.clone())
    }

    pub(crate) fn debug_scope_for(
        file: &Path,
        chain: &[String],
        line: Option<u32>,
        nodes: Option<&[TestNode]>,
        runner: tempest_test::RunnerKind,
    ) -> Scope {
        if chain.is_empty() {
            return Scope::File(file.to_owned());
        }
        if let Some(nodes) = nodes {
            return Self::scope_for_nodes(file, chain, line, nodes);
        }
        // A result can refer to a file that has never been opened in the editor.
        tempest_project::read_bounded(file, MAX_DEBUG_SOURCE_BYTES)
            .ok()
            .and_then(|source| String::from_utf8(source).ok())
            .map_or_else(
                || Scope::File(file.to_owned()),
                |source| {
                    Self::scope_for_nodes(
                        file,
                        chain,
                        line,
                        &tempest_test::list_tests_for(runner, file, &source),
                    )
                },
            )
    }

    fn scope_for_nodes(
        file: &Path,
        chain: &[String],
        line: Option<u32>,
        nodes: &[TestNode],
    ) -> Scope {
        let file_scope = || Scope::File(file.to_owned());
        let mut matches = Vec::new();
        matching_nodes(nodes, chain, line, &mut matches);
        let [target] = matches.as_slice() else {
            return file_scope();
        };
        let selectable = |names: &[String]| {
            let mut matches = Vec::new();
            matching_nodes(nodes, names, None, &mut matches);
            matches.len() == 1
        };
        match target.kind {
            NodeKind::Test if selectable(chain) => Scope::Test {
                file: file.to_owned(),
                names: chain.to_vec(),
            },
            NodeKind::Suite => {
                let mut tests = Vec::new();
                if collect_leaves(file, &target.children, &mut chain.to_vec(), &mut tests)
                    && !tests.is_empty()
                    && tests.iter().all(|(_, names)| selectable(names))
                {
                    Scope::Failed(tests)
                } else {
                    file_scope()
                }
            }
            _ => file_scope(),
        }
    }

    pub fn begin(&mut self, run: LastRun) -> u64 {
        self.stop();
        self.epoch += 1;
        self.last = Some(run);
        self.running = true;
        self.error = None;
        self.tree.complete = false;
        self.rows_dirty = true;
        self.run_output.clear();
        self.file_output.clear();
        self.invocation_files.clear();
        self.jest_all = false;
        self.epoch
    }

    pub fn accepts(&self, epoch: u64) -> bool {
        self.running && epoch == self.epoch
    }

    pub(crate) fn failed_for_last(
        &self,
        runner: RunnerKind,
    ) -> impl Iterator<Item = (&Path, &[String])> {
        let package = self.last.as_ref().map(|last| last.package_dir.as_path());
        let matches = move |owner: &FailureOwner| {
            Some(owner.package_dir.as_path()) == package && owner.runner == runner
        };
        self.failure_owners
            .iter()
            .filter(move |(file, _)| package.is_some_and(|package| file.starts_with(package)))
            .flat_map(move |(file, owners)| {
                let has_leaves = owners
                    .iter()
                    .any(|(names, owner)| !names.is_empty() && matches(owner));
                owners.iter().filter_map(move |(names, owner)| {
                    (matches(owner) && (!names.is_empty() || !has_leaves))
                        .then_some((file.as_path(), names.as_slice()))
                })
            })
    }

    pub(crate) fn apply_from_runner(&mut self, epoch: u64, event: &TestEvent, runner: RunnerKind) {
        if !self.apply(epoch, event) {
            return;
        }
        let Some(last) = &self.last else {
            return;
        };
        let owner = FailureOwner {
            package_dir: last.package_dir.clone(),
            runner,
        };
        match event {
            TestEvent::Started { file, names } if !names.is_empty() => {
                self.record_failure(file, names, false, &owner);
            }
            TestEvent::Finished { file, test } if !test.names.is_empty() => {
                self.record_failure(file, &test.names, test.status == Status::Failed, &owner);
            }
            TestEvent::FileFinished { file, failed, .. } => {
                self.record_failure(file, &[], *failed, &owner);
            }
            TestEvent::Completed {
                report: Some(report),
                ..
            } => {
                if report.all_files {
                    let paths: HashSet<_> = report.files.iter().map(|file| &file.path).collect();
                    self.failure_owners.retain(|file, _| paths.contains(file));
                }
                for file in &report.files {
                    if !report.partial {
                        self.failure_owners.remove(&file.path);
                    }
                    self.record_failure(&file.path, &[], file.failed, &owner);
                    for test in file.tests.iter().filter(|test| !test.names.is_empty()) {
                        self.record_failure(
                            &file.path,
                            &test.names,
                            test.status == Status::Failed,
                            &owner,
                        );
                    }
                }
            }
            _ => {}
        }
    }

    fn record_failure(
        &mut self,
        file: &Path,
        names: &[String],
        failed: bool,
        owner: &FailureOwner,
    ) {
        if failed {
            self.failure_owners
                .entry(file.to_owned())
                .or_default()
                .insert(names.to_vec(), owner.clone());
        } else if let Some(owners) = self.failure_owners.get_mut(file) {
            owners.remove(names);
            if owners.is_empty() {
                self.failure_owners.remove(file);
            }
        }
    }

    pub fn apply(&mut self, epoch: u64, event: &TestEvent) -> bool {
        if !self.accepts(epoch) {
            return false;
        }
        match event {
            TestEvent::InvocationStarted { files } => {
                self.invocation_files.clone_from(files);
                self.jest_all |= files.is_empty()
                    && self
                        .last
                        .as_ref()
                        .is_some_and(|run| run.scope == Scope::All);
                for file in files {
                    self.file_output.insert(file.clone(), Vec::new());
                }
            }
            TestEvent::InvocationEnded => self.invocation_files.clear(),
            TestEvent::Output { bytes, .. } => {
                self.run_output.extend_from_slice(bytes);
                for file in &self.invocation_files {
                    self.file_output
                        .get_mut(file)
                        .expect("started invocation")
                        .extend_from_slice(bytes);
                }
            }
            TestEvent::Coverage(_) => {}
            _ => {
                self.tree.apply(event);
                self.rows_dirty = true;
            }
        }
        if matches!(event, TestEvent::Completed { .. }) {
            self.running = false;
            self.invocation_files.clear();
        }
        true
    }

    pub fn stop(&mut self) {
        self.apply(
            self.epoch,
            &TestEvent::Completed {
                report: None,
                code: None,
                signal: None,
            },
        );
    }
}

impl TestRuns {
    pub fn flush_rows(&mut self) {
        if !std::mem::take(&mut self.rows_dirty) {
            return;
        }
        let (roots, branches) = self.result_nodes("");
        self.rows.set_roots(roots);
        for key in branches.difference(&self.known_branches) {
            self.rows.toggle(key);
        }
        self.known_branches = branches;
        self.rows.prune();
        self.refresh_filter();
    }

    pub fn filter(&mut self, query: &str) {
        let query = query.to_lowercase();
        if self.query != query {
            self.query = query;
            self.refresh_filter();
        }
    }

    pub fn visible_rows(&self) -> &VirtualTree<ResultRow> {
        self.filtered_rows.as_ref().unwrap_or(&self.rows)
    }

    pub fn visible_rows_mut(&mut self) -> &mut VirtualTree<ResultRow> {
        self.filtered_rows.as_mut().unwrap_or(&mut self.rows)
    }

    fn refresh_filter(&mut self) {
        if self.query.is_empty() {
            self.filtered_rows = None;
            return;
        }
        let previous = self.visible_rows().selected().cloned();
        let (roots, branches) = self.result_nodes(&self.query);
        let mut filtered = VirtualTree::default();
        filtered.set_roots(roots);
        for key in &branches {
            filtered.toggle(key);
        }
        filtered.select(previous);
        self.filtered_rows = Some(filtered);
    }

    fn result_nodes(&self, query: &str) -> (Vec<Node<ResultRow>>, BTreeSet<Key>) {
        let mut branches = BTreeSet::new();
        let mut key = vec!["results".into()];
        let children = self
            .tree
            .files
            .iter()
            .enumerate()
            .filter_map(|(index, file)| {
                let part = file.path.to_string_lossy().into_owned();
                key.push(part.clone());
                let mut indices = vec![index];
                let children =
                    result_children(&file.children, &mut indices, &mut key, &mut branches, query);
                if !children.is_empty() {
                    branches.insert(key.clone());
                }
                key.pop();
                let name = file
                    .path
                    .file_name()
                    .unwrap_or(file.path.as_os_str())
                    .to_string_lossy();
                (!children.is_empty() || name_matches(&name, query)).then(|| Node {
                    part,
                    value: ResultRow {
                        kind: RowKind::File,
                        name: name.into_owned(),
                        status: file.status,
                        duration_ms: None,
                        line: Some(1),
                        indices,
                    },
                    expandable: !children.is_empty(),
                    children: Some(children),
                })
            })
            .collect::<Vec<_>>();
        if !children.is_empty() {
            branches.insert(key);
        }
        if children.is_empty() && !name_matches("Test results", query) {
            return (Vec::new(), branches);
        }
        (
            vec![Node {
                part: "results".into(),
                value: ResultRow {
                    kind: RowKind::Root,
                    name: "Test results".into(),
                    status: if self.running {
                        Status::Running
                    } else {
                        [
                            Status::Failed,
                            Status::Passed,
                            Status::Skipped,
                            Status::Todo,
                        ]
                        .into_iter()
                        .find(|status| self.tree.files.iter().any(|file| file.status == *status))
                        .unwrap_or(Status::Unknown)
                    },
                    duration_ms: None,
                    line: None,
                    indices: Vec::new(),
                },
                expandable: !children.is_empty(),
                children: Some(children),
            }],
            branches,
        )
    }

    pub fn file_for(&self, row: &ResultRow) -> Option<&Path> {
        let file = self.tree.files.get(*row.indices.first()?)?;
        Some(&file.path)
    }

    pub fn output_for(&self, key: &Key) -> OutputView {
        let Some(row) = self.visible_rows().get(key) else {
            return OutputView::default();
        };
        if row.kind == RowKind::Root {
            return OutputView {
                failures: Vec::new(),
                console: String::from_utf8_lossy(&self.run_output).into_owned(),
            };
        }
        let Some((&index, chain)) = row.indices.split_first() else {
            return OutputView::default();
        };
        let file = &self.tree.files[index];
        if row.kind == RowKind::File {
            return OutputView {
                failures: file
                    .message
                    .iter()
                    .map(|message| Failure {
                        message: message.clone(),
                        location: None,
                    })
                    .collect(),
                console: String::from_utf8_lossy(&self.run_output).into_owned(),
            };
        }
        let mut children = &file.children;
        let mut node = None;
        for &index in chain {
            let child = &children[index];
            node = Some(child);
            children = &child.children;
        }
        let Some(node) = node else {
            return OutputView::default();
        };
        let console = if let Some(bytes) = self.file_output.get(&file.path) {
            String::from_utf8_lossy(bytes).into_owned()
        } else if self.jest_all {
            String::from_utf8_lossy(&self.run_output).into_owned()
        } else {
            node.output.concat()
        };
        OutputView {
            failures: node.failures.clone(),
            console,
        }
    }
}

fn result_children(
    nodes: &[TreeNode],
    indices: &mut Vec<usize>,
    key: &mut Key,
    branches: &mut BTreeSet<Key>,
    query: &str,
) -> Vec<Node<ResultRow>> {
    nodes
        .iter()
        .enumerate()
        .filter_map(|(index, node)| {
            indices.push(index);
            let kind = match node.kind {
                NodeKind::Suite => RowKind::Suite,
                NodeKind::Test => RowKind::Test,
            };
            let part = node.name.clone();
            key.push(part.clone());
            let children = result_children(&node.children, indices, key, branches, query);
            if !children.is_empty() {
                branches.insert(key.clone());
            }
            let row = (!children.is_empty() || name_matches(&node.name, query)).then(|| Node {
                part,
                value: ResultRow {
                    kind,
                    name: node.name.clone(),
                    status: node.status,
                    duration_ms: node.duration_ms,
                    line: node.line,
                    indices: indices.clone(),
                },
                expandable: !children.is_empty(),
                children: Some(children),
            });
            indices.pop();
            key.pop();
            row
        })
        .collect()
}

fn name_matches(name: &str, query: &str) -> bool {
    query.is_empty() || name.to_lowercase().contains(query)
}

pub fn package_dir_for(file: &Path, root: &Path) -> Option<PathBuf> {
    file.parent()?
        .ancestors()
        .take_while(|directory| directory.starts_with(root))
        .find(|directory| directory.join("package.json").is_file())
        .map(Path::to_owned)
}

fn listed_name(node: &TestNode) -> &str {
    node.name.as_deref().unwrap_or("<dynamic>")
}

fn gutter_rows(nodes: &[TestNode], chain: &mut Vec<String>, tests: &mut Vec<GutterTest>) {
    for node in nodes {
        let name = listed_name(node);
        chain.push(name.to_owned());
        tests.push(GutterTest {
            row: node.line.saturating_sub(1) as usize,
            chain: chain.clone(),
            kind: node.kind,
            dynamic: node.dynamic || node.name.is_none(),
            status: match node.modifier {
                Some(tempest_test::Modifier::Skip) => Status::Skipped,
                Some(tempest_test::Modifier::Todo) => Status::Todo,
                _ => Status::Unknown,
            },
        });
        gutter_rows(&node.children, chain, tests);
        chain.pop();
    }
}

fn has_failed_node(nodes: &[TreeNode], names: &[String]) -> bool {
    let Some((name, descendants)) = names.split_first() else {
        return false;
    };
    nodes.iter().filter(|node| node.name == *name).any(|node| {
        if descendants.is_empty() {
            node.kind == NodeKind::Test && node.status == Status::Failed
        } else {
            node.kind == NodeKind::Suite && has_failed_node(&node.children, descendants)
        }
    })
}

fn matching_nodes<'a>(
    nodes: &'a [TestNode],
    chain: &[String],
    line: Option<u32>,
    matches: &mut Vec<&'a TestNode>,
) {
    let Some((name, descendants)) = chain.split_first() else {
        return;
    };
    for node in nodes.iter().filter(|node| listed_name(node) == name) {
        if node.dynamic || node.name.is_none() {
            continue;
        }
        if descendants.is_empty() {
            if line.is_none_or(|line| line == node.line) {
                matches.push(node);
            }
        } else {
            matching_nodes(&node.children, descendants, line, matches);
        }
    }
}

fn collect_leaves(
    file: &Path,
    nodes: &[TestNode],
    chain: &mut Vec<String>,
    tests: &mut Vec<(PathBuf, Vec<String>)>,
) -> bool {
    for node in nodes {
        let Some(name) = node.name.as_ref().filter(|_| !node.dynamic) else {
            return false;
        };
        chain.push(name.clone());
        let selectable = match node.kind {
            NodeKind::Test => {
                tests.push((file.to_owned(), chain.clone()));
                true
            }
            NodeKind::Suite => collect_leaves(file, &node.children, chain, tests),
        };
        chain.pop();
        if !selectable {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempest_test::{TestReport, list_tests};

    const FILE: &str = "/project/math.test.js";
    const SOURCE: &str = "describe('math', () => {\n  it('adds', () => {});\n  describe('nested', () => {\n    it('subtracts', () => {});\n  });\n});";

    fn names(chain: &[&str]) -> Vec<String> {
        chain.iter().map(|name| (*name).to_owned()).collect()
    }

    fn listed(source: &str) -> TestRuns {
        let mut state = TestRuns::default();
        let file = Path::new(FILE);
        state.expect_listing(file, 1);
        assert!(state.set_listed(file, 1, list_tests(file, source)));
        state
    }

    fn begin(state: &mut TestRuns) -> u64 {
        state.begin(LastRun {
            package_dir: "/project".into(),
            scope: Scope::File(FILE.into()),
        })
    }

    #[test]
    fn gutter_tests_follow_the_listed_lines() {
        let state = listed(SOURCE);
        let rows = state.gutter_tests(Path::new(FILE));
        let summary: Vec<_> = rows.iter().map(|test| (test.row, test.kind)).collect();
        assert_eq!(
            summary,
            [
                (0, NodeKind::Suite),
                (1, NodeKind::Test),
                (2, NodeKind::Suite),
                (3, NodeKind::Test)
            ]
        );
        assert_eq!(rows[3].chain, ["math", "nested", "subtracts"]);
    }

    #[test]
    fn a_test_runs_with_scope_test() {
        let state = listed(SOURCE);
        let chain = names(&["math", "adds"]);
        assert_eq!(
            state.scope_for(Path::new(FILE), &chain, None),
            Scope::Test {
                file: FILE.into(),
                names: chain
            }
        );
    }

    #[test]
    fn a_describe_runs_its_descendant_leaves() {
        let state = listed(SOURCE);
        assert_eq!(
            state.scope_for(Path::new(FILE), &names(&["math"]), None),
            Scope::Failed(vec![
                (FILE.into(), names(&["math", "adds"])),
                (FILE.into(), names(&["math", "nested", "subtracts"])),
            ])
        );
    }

    #[test]
    fn a_describe_with_a_dynamic_descendant_runs_the_file() {
        let state = listed(&SOURCE.replace("it('subtracts',", "it.each([1])('row %i',"));
        let rows = state.gutter_tests(Path::new(FILE));
        assert!(rows[3].dynamic);
        assert_eq!(
            state.scope_for(Path::new(FILE), &names(&["math"]), None),
            Scope::File(FILE.into())
        );
        assert_eq!(
            state.scope_for(Path::new(FILE), &rows[3].chain, Some(4)),
            Scope::File(FILE.into())
        );
    }

    #[test]
    fn relisting_keeps_results() {
        let mut state = listed(SOURCE);
        let epoch = begin(&mut state);
        let file = Path::new(FILE);
        state.apply(
            epoch,
            &TestEvent::Finished {
                file: file.into(),
                test: TestReport {
                    names: names(&["math", "adds"]),
                    status: Status::Passed,
                    line: None,
                    duration_ms: Some(18),
                    failures: Vec::new(),
                },
            },
        );
        state.expect_listing(file, 2);
        assert!(state.set_listed(file, 2, list_tests(file, &format!("\n{SOURCE}"))));
        let rows = state.gutter_tests(file);
        assert_eq!((rows[1].row, rows[1].status), (2, Status::Passed));
        assert_eq!(
            state.tree.file(file).unwrap().children[0].children[0].duration_ms,
            Some(18)
        );
    }

    #[test]
    fn a_listing_older_than_the_document_is_dropped() {
        let mut state = listed(SOURCE);
        let file = Path::new(FILE);
        state.expect_listing(file, 3);
        assert!(!state.set_listed(file, 2, list_tests(file, "it('older', () => {});")));
        assert!(state.set_listed(file, 3, list_tests(file, "it('current', () => {});")));
        assert_eq!(state.gutter_tests(file)[0].chain, ["current"]);
    }

    #[test]
    fn the_package_directory_is_the_nearest_package_json_inside_the_root() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("project");
        let package = root.join("packages/app");
        let source = package.join("src");
        std::fs::create_dir_all(&source).unwrap();
        let file = source.join("math.test.ts");
        std::fs::write(directory.path().join("package.json"), "{}").unwrap();
        assert_eq!(package_dir_for(&file, &root), None);
        std::fs::write(root.join("package.json"), "{}").unwrap();
        assert_eq!(package_dir_for(&file, &root), Some(root.clone()));
        std::fs::write(package.join("package.json"), "{}").unwrap();
        assert_eq!(package_dir_for(&file, &root), Some(package));
        assert_eq!(package_dir_for(&file, &root.join("elsewhere")), None);
    }

    #[test]
    fn events_from_a_stopped_run_do_not_touch_the_rerun() {
        let mut state = listed(SOURCE);
        let stopped = begin(&mut state);
        let started = TestEvent::Started {
            file: FILE.into(),
            names: names(&["math", "adds"]),
        };
        assert!(state.apply(stopped, &started));
        state.stop();
        assert_eq!(
            state.gutter_tests(Path::new(FILE))[1].status,
            Status::Unknown
        );

        let current = begin(&mut state);
        assert!(state.apply(current, &started));
        assert!(!state.apply(
            stopped,
            &TestEvent::TestOutput {
                file: FILE.into(),
                names: names(&["math", "adds"]),
                stderr: false,
                text: "from stopped run".into(),
            }
        ));
        let completed = TestEvent::Completed {
            report: None,
            code: None,
            signal: Some(15),
        };
        assert!(!state.apply(stopped, &completed));
        assert!(state.running);
        assert_eq!(
            state.gutter_tests(Path::new(FILE))[1].status,
            Status::Running
        );
        assert!(
            state.tree.files[0].children[0].children[0]
                .output
                .is_empty()
        );
        assert!(state.apply(current, &completed));
        assert!(!state.running);
    }

    fn result_key(chain: &[&str]) -> Key {
        names(
            &["results", FILE]
                .into_iter()
                .chain(chain.iter().copied())
                .collect::<Vec<_>>(),
        )
    }

    #[test]
    fn rows_are_root_file_suite_test() {
        let mut state = listed(SOURCE);
        state.flush_rows();
        let root = state.rows.get(&names(&["results"])).unwrap();
        assert_eq!(root.kind, RowKind::Root);
        for (chain, kind, line) in [
            (&[][..], RowKind::File, 1),
            (&["math"][..], RowKind::Suite, 1),
            (&["math", "adds"][..], RowKind::Test, 2),
        ] {
            let key = result_key(chain);
            assert!(state.rows.rows().iter().any(|row| row.key == key));
            let row = state.rows.get(&key).unwrap();
            assert_eq!((row.kind, row.line), (kind, Some(line)));
            assert_eq!(state.file_for(row), Some(Path::new(FILE)));
        }
    }

    #[test]
    fn durations_format_as_milliseconds_and_seconds() {
        assert_eq!(format_duration(0), "0 ms");
        assert_eq!(format_duration(999), "999 ms");
        assert_eq!(format_duration(1000), "1.00 s");
        assert_eq!(format_duration(1475), "1.48 s");
    }

    #[test]
    fn a_vitest_test_shows_its_own_console_after_completed_with_duration() {
        let mut state = listed(SOURCE);
        let epoch = begin(&mut state);
        let mut test = TestReport {
            names: names(&["math", "adds"]),
            status: Status::Passed,
            line: None,
            duration_ms: Some(1540),
            failures: Vec::new(),
        };
        state.apply(
            epoch,
            &TestEvent::Finished {
                file: FILE.into(),
                test: test.clone(),
            },
        );
        state.apply(
            epoch,
            &TestEvent::TestOutput {
                file: FILE.into(),
                names: test.names.clone(),
                stderr: false,
                text: "console from the test".into(),
            },
        );
        state.apply(
            epoch,
            &TestEvent::Output {
                stderr: false,
                bytes: b"other run output".to_vec(),
            },
        );
        test.duration_ms = None;
        state.apply(
            epoch,
            &TestEvent::Completed {
                report: Some(tempest_test::Report {
                    partial: false,
                    all_files: false,
                    files: vec![tempest_test::FileReport {
                        path: FILE.into(),
                        failed: false,
                        message: None,
                        tests: vec![test],
                    }],
                }),
                code: Some(0),
                signal: None,
            },
        );
        state.flush_rows();
        let key = result_key(&["math", "adds"]);
        let row = state.rows.get(&key).unwrap();
        assert_eq!(row.duration_ms, Some(1540));
        assert_eq!(row.line, Some(2));
        assert_eq!(state.output_for(&key).console, "console from the test");
    }

    #[test]
    fn a_jest_test_shows_its_failures_and_its_files_output() {
        let mut state = listed(SOURCE);
        let epoch = begin(&mut state);
        let the_failure = Failure {
            message: "expected two".into(),
            location: Some(tempest_test::Location {
                file: FILE.into(),
                line: 2,
                column: None,
            }),
        };
        for (file, output) in [("/project/other.test.js", "other"), (FILE, "own")] {
            state.apply(
                epoch,
                &TestEvent::InvocationStarted {
                    files: vec![file.into()],
                },
            );
            state.apply(
                epoch,
                &TestEvent::Output {
                    stderr: false,
                    bytes: output.as_bytes().to_vec(),
                },
            );
            state.apply(epoch, &TestEvent::InvocationEnded);
        }
        state.apply(
            epoch,
            &TestEvent::Finished {
                file: FILE.into(),
                test: TestReport {
                    names: names(&["math", "adds"]),
                    status: Status::Failed,
                    line: None,
                    duration_ms: Some(9),
                    failures: vec![the_failure.clone()],
                },
            },
        );
        state.stop();
        state.flush_rows();
        assert_eq!(
            state.output_for(&result_key(&["math", "adds"])),
            OutputView {
                failures: vec![the_failure],
                console: "own".into(),
            }
        );
        assert_eq!(state.output_for(&result_key(&[])).console, "otherown");
    }

    #[test]
    fn a_file_shows_the_run_output_and_jest_all_uses_it_for_tests() {
        let mut state = listed(SOURCE);
        let epoch = state.begin(LastRun {
            package_dir: "/project".into(),
            scope: Scope::All,
        });
        state.apply(epoch, &TestEvent::InvocationStarted { files: Vec::new() });
        for bytes in [&[0xc3][..], &[0xa9][..]] {
            state.apply(
                epoch,
                &TestEvent::Output {
                    stderr: false,
                    bytes: bytes.to_vec(),
                },
            );
        }
        state.apply(epoch, &TestEvent::InvocationEnded);
        state.flush_rows();
        for key in [
            names(&["results"]),
            result_key(&[]),
            result_key(&["math", "adds"]),
        ] {
            assert_eq!(state.output_for(&key).console, "é");
        }
    }

    #[test]
    fn expansion_survives_relisting() {
        let mut state = listed(SOURCE);
        let suite = result_key(&["math"]);
        let leaf = result_key(&["math", "adds"]);
        state.flush_rows();
        state.rows.toggle(&suite);
        state.expect_listing(Path::new(FILE), 2);
        state.set_listed(Path::new(FILE), 2, list_tests(Path::new(FILE), SOURCE));
        state.flush_rows();
        assert!(!state.rows.expanded().contains(&suite));
        assert!(!state.rows.rows().iter().any(|row| row.key == leaf));
        state.rows.toggle(&suite);
        assert!(state.rows.rows().iter().any(|row| row.key == leaf));
    }

    #[test]
    fn search_keeps_matches_and_their_ancestors_case_insensitively() {
        let mut state = listed(SOURCE);
        state.flush_rows();
        let suite = result_key(&["math"]);
        state.rows.toggle(&suite);
        state.filter("SuBtRaCtS");
        let keys = state
            .visible_rows()
            .rows()
            .iter()
            .map(|row| row.key.clone())
            .collect::<Vec<_>>();
        assert_eq!(
            keys,
            [
                names(&["results"]),
                result_key(&[]),
                suite.clone(),
                result_key(&["math", "nested"]),
                result_key(&["math", "nested", "subtracts"]),
            ]
        );
        state.filter("no such test");
        assert!(state.visible_rows().is_empty());
        state.filter("");
        assert!(!state.rows.expanded().contains(&suite));
    }

    #[test]
    fn an_empty_query_shows_every_row() {
        let mut state = listed(SOURCE);
        state.flush_rows();
        let count = state.rows.len();
        state.filter("ADD");
        assert!(state.visible_rows().len() < count);
        state.filter("");
        assert_eq!(state.visible_rows().len(), count);
    }

    #[test]
    fn beginning_a_run_while_one_is_live_completes_it_and_drops_its_events() {
        let mut state = listed(SOURCE);
        let first = begin(&mut state);
        let adds = names(&["math", "adds"]);
        let started = TestEvent::Started {
            file: FILE.into(),
            names: adds.clone(),
        };
        assert!(state.apply(first, &started));
        assert_eq!(
            state.gutter_tests(Path::new(FILE))[1].status,
            Status::Running
        );
        let second = begin(&mut state);
        assert_ne!(first, second);
        assert!(state.running);
        assert_ne!(
            state.gutter_tests(Path::new(FILE))[1].status,
            Status::Running
        );
        let finished = TestEvent::Finished {
            file: FILE.into(),
            test: TestReport {
                names: adds,
                status: Status::Failed,
                line: None,
                duration_ms: Some(3),
                failures: Vec::new(),
            },
        };
        assert!(!state.apply(first, &finished));
        assert!(state.tree.failed().is_empty());
        assert!(state.apply(second, &finished));
        assert_eq!(
            state.gutter_tests(Path::new(FILE))[1].status,
            Status::Failed
        );
    }

    #[test]
    fn running_the_second_of_two_same_named_describes_runs_its_own_tests() {
        let source = "describe('math', () => {\n  it('adds', () => {});\n});\ndescribe('math', () => {\n  it('subtracts', () => {});\n});";
        let state = listed(source);
        let rows = state.gutter_tests(Path::new(FILE));
        assert_eq!((rows[2].row, rows[2].kind), (3, NodeKind::Suite));
        let file = Path::new(FILE);
        let chain = &rows[2].chain;
        let expected = Scope::Failed(vec![(FILE.into(), names(&["math", "subtracts"]))]);
        assert_eq!(state.scope_for(file, chain, Some(4)), expected);
        assert_eq!(
            TestRuns::debug_scope_for(
                file,
                chain,
                Some(4),
                state.listed_nodes(file).as_deref(),
                tempest_test::RunnerKind::Jest,
            ),
            expected
        );
        let ambiguous = listed(&source.replace("subtracts", "adds"));
        assert_eq!(
            ambiguous.scope_for(file, chain, Some(4)),
            Scope::File(FILE.into())
        );
        assert_eq!(
            TestRuns::debug_scope_for(
                file,
                chain,
                Some(4),
                ambiguous.listed_nodes(file).as_deref(),
                tempest_test::RunnerKind::Jest,
            ),
            Scope::File(FILE.into())
        );
    }
}

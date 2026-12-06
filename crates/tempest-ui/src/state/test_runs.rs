use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

use tempest_test::{
    Attachment, Failure, NodeKind, PlaywrightFailureGroup, RunnerKind, RunnerOptions, Scope,
    StackLine, Status, TestEvent, TestNode, TestTree, TreeNode,
};

use super::{
    coverage::{CoverageResult, CoverageState},
    virtual_tree::{Key, Node, VirtualTree},
};

const MAX_DEBUG_SOURCE_BYTES: u64 = 8 * 1024 * 1024;

const NODE_OUTPUT_LIMIT: usize = 32 * 1024;
const FILE_OUTPUT_LIMIT: usize = 64 * 1024;
const RUN_OUTPUT_LIMIT: usize = 256 * 1024;
const TOTAL_OUTPUT_LIMIT: usize = 512 * 1024;
const TRUNCATED: &str = "[Output truncated]";

#[derive(Default)]
struct Console {
    text: String,
    pending: [Vec<u8>; 2],
    truncated: bool,
}

impl Console {
    fn append_bytes(
        &mut self,
        stderr: bool,
        bytes: &[u8],
        limit: usize,
        remaining: &mut usize,
    ) -> bool {
        if bytes.is_empty() || self.truncated {
            return false;
        }
        let before = self.text.len();
        let capacity = limit.saturating_sub(before).min(*remaining);
        let take = bytes.len().min(capacity + 3);
        let pending = &mut self.pending[usize::from(stderr)];
        let input = if pending.is_empty() {
            Cow::Borrowed(&bytes[..take])
        } else {
            let mut input = std::mem::take(pending);
            input.extend_from_slice(&bytes[..take]);
            Cow::Owned(input)
        };
        let mut chunks = input.utf8_chunks().peekable();
        while let Some(chunk) = chunks.next() {
            if !append_text(&mut self.text, chunk.valid(), limit, remaining) {
                self.truncated = true;
                break;
            }
            let invalid = chunk.invalid();
            if invalid.is_empty() {
                continue;
            }
            if chunks.peek().is_none()
                && std::str::from_utf8(invalid)
                    .unwrap_err()
                    .error_len()
                    .is_none()
            {
                pending.extend_from_slice(invalid);
            } else if !append_text(&mut self.text, "�", limit, remaining) {
                self.truncated = true;
                break;
            }
        }
        self.truncated |= take < bytes.len();
        if self.truncated {
            self.pending.iter_mut().for_each(Vec::clear);
        }
        self.truncated || self.text.len() != before
    }

    fn finish(&mut self, limit: usize, remaining: &mut usize) {
        for pending in &mut self.pending {
            if !pending.is_empty() {
                pending.clear();
                self.truncated |= !append_text(&mut self.text, "�", limit, remaining);
            }
        }
    }

    fn display(&self, run_truncated: bool) -> String {
        display_console(self.text.clone(), self.truncated || run_truncated)
    }
}

// Charge the decoded bytes. Invalid UTF-8 can expand to three bytes per replacement.
fn append_text(text: &mut String, chunk: &str, limit: usize, remaining: &mut usize) -> bool {
    let available = limit.saturating_sub(text.len()).min(*remaining);
    let mut end = available.min(chunk.len());
    while !chunk.is_char_boundary(end) {
        end -= 1;
    }
    text.push_str(&chunk[..end]);
    *remaining -= end;
    end == chunk.len()
}

fn display_console(mut text: String, truncated: bool) -> String {
    if truncated {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(TRUNCATED);
    }
    text
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    Root,
    File,
    Suite,
    Test,
    Project,
    CargoTarget,
}

pub struct ResultRow {
    pub name: String,
    pub kind: RowKind,
    pub status: Status,
    pub duration_ms: Option<u64>,
    pub line: Option<u32>,
    indices: Vec<usize>,
    pub(crate) project: Option<String>,
}

#[derive(Debug, Default, PartialEq)]
pub struct OutputView {
    pub failures: Vec<Failure>,
    pub console: String,
    pub attachments: Vec<Attachment>,
}

pub(crate) fn project_frame(root: &Path, frame: &StackLine) -> bool {
    frame.location.as_ref().is_some_and(|location| {
        let file = &location.file;
        file.is_absolute()
            && file.starts_with(root)
            && !file.components().any(|part| {
                part == std::path::Component::ParentDir || part.as_os_str() == "node_modules"
            })
    })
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
    pub options: RunnerOptions,
    pub coverage: bool,
}

impl LastRun {
    fn project_selection(&self) -> Option<(&Path, &[String])> {
        if matches!(self.scope, Scope::PlaywrightFailed(_)) {
            Some((&self.package_dir, &[]))
        } else if !self.options.projects.is_empty() {
            Some((&self.package_dir, &self.options.projects))
        } else {
            None
        }
    }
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
    pub projects: Vec<String>,
    pub selected_projects: Vec<String>,
    pub headed: bool,
    pub coverage: CoverageState,
    pending_coverage: Option<CoverageResult>,
    pub(crate) coverage_started_at: Option<SystemTime>,
    pub last: Option<LastRun>,
    pub running: bool,
    pub error: Option<String>,
    listings: HashMap<PathBuf, Listing>,
    epoch: u64,
    pub rows: VirtualTree<ResultRow>,
    rows_dirty: bool,
    known_branches: BTreeSet<Key>,
    run_output: Console,
    file_output: HashMap<PathBuf, Console>,
    remaining_output: usize,
    run_truncated: bool,
    output_revision: u64,
    invocation_files: Vec<PathBuf>,
    failure_owners: BTreeMap<PathBuf, BTreeMap<Vec<String>, FailureOwner>>,
    jest_all: bool,
    query: String,
    filtered_rows: Option<VirtualTree<ResultRow>>,
    cargo_files: HashMap<PathBuf, CargoFile>,
}

struct CargoFile {
    relative: String,
    targets: BTreeMap<PathBuf, String>,
}

impl CargoFile {
    fn group(&self) -> (String, String) {
        let mut part = String::from("cargo:");
        for source in self.targets.keys() {
            part.push_str(&source.to_string_lossy());
            part.push('\0');
        }
        let label = self
            .targets
            .values()
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        (part, label)
    }
}

impl TestRuns {
    pub(crate) fn set_cargo_target(
        &mut self,
        root: &Path,
        file: &Path,
        source: PathBuf,
        label: Option<String>,
    ) {
        let relative = |path: &Path| {
            path.strip_prefix(root)
                .ok()
                .map(|path| path.to_string_lossy().into_owned())
        };
        let (Some(path), Some(target)) = (relative(file), relative(&source)) else {
            return;
        };
        let file = self
            .cargo_files
            .entry(file.to_owned())
            .or_insert_with(|| CargoFile {
                relative: path,
                targets: BTreeMap::new(),
            });
        let label = label.unwrap_or(target);
        if file.targets.get(&source) != Some(&label) {
            file.targets.insert(source, label);
            self.rows_dirty = true;
        }
    }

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
            let before = self
                .tree
                .file(file)
                .map_or(0, |file| node_output_bytes(&file.children));
            if file.extension().is_some_and(|extension| extension == "rs") {
                self.tree.set_cargo_listed(file, &nodes, &listing.nodes);
            } else {
                self.tree.set_listed(file, &nodes);
            }
            if let Some(result) = self.tree.file(file) {
                self.remaining_output += before - node_output_bytes(&result.children);
                if let Some(owners) = self.failure_owners.get_mut(file) {
                    owners.retain(|names, _| {
                        names.is_empty() || has_failed_node(&result.children, names)
                    });
                    if owners.is_empty() {
                        self.failure_owners.remove(file);
                    }
                }
            }
            self.rows_dirty = true;
            self.output_revision += 1;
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

    pub(crate) fn has_gutter_tests(&self, file: &Path) -> bool {
        self.listings
            .get(file)
            .is_some_and(|listing| !listing.rows.is_empty())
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
        if self
            .last
            .as_ref()
            .is_none_or(|last| last.package_dir != run.package_dir)
        {
            self.projects.clear();
        }
        self.coverage.running = run.coverage;
        self.coverage_started_at = run.coverage.then(SystemTime::now);
        self.last = Some(run);
        self.running = true;
        self.error = None;
        self.tree.complete = false;
        self.rows_dirty = true;
        self.run_output = Console::default();
        self.file_output.clear();
        for file in &mut self.tree.files {
            clear_node_output(&mut file.children);
        }
        self.remaining_output = TOTAL_OUTPUT_LIMIT;
        self.run_truncated = false;
        self.output_revision += 1;
        self.invocation_files.clear();
        self.jest_all = false;
        self.epoch
    }

    pub fn accepts(&self, epoch: u64) -> bool {
        self.running && epoch == self.epoch
    }

    pub(crate) fn receive_coverage(&mut self, epoch: u64, result: CoverageResult) {
        if self.accepts(epoch) && self.coverage.running {
            self.pending_coverage = Some(result);
        }
    }

    pub(crate) fn current_epoch(&self) -> u64 {
        self.epoch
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
            .filter(move |(file, _)| {
                if runner == RunnerKind::Cargo {
                    // Run All can report sibling workspace members. The recorded owner
                    // still ties those results to the package that initiated the run.
                    return true;
                }
                package.is_some_and(|package| file.starts_with(package))
            })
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

    pub(crate) fn playwright_failure_groups(
        &self,
        fallback: &[String],
    ) -> Vec<PlaywrightFailureGroup> {
        let mut groups = BTreeMap::<Vec<String>, Vec<_>>::new();
        for (path, names) in self.failed_for_last(RunnerKind::Playwright) {
            let mut projects = BTreeSet::new();
            if let Some(file) = self.tree.file(path) {
                collect_failing_projects(&file.children, names, &mut projects);
            }
            let projects = if projects.is_empty() {
                fallback.to_vec()
            } else {
                projects.into_iter().collect()
            };
            groups
                .entry(projects)
                .or_default()
                .push((path.to_owned(), names.to_vec()));
        }
        groups
            .into_iter()
            .map(|(projects, tests)| PlaywrightFailureGroup { projects, tests })
            .collect()
    }

    pub(crate) fn forget_cargo_failures(&mut self, file: &Path) {
        if let Some(owners) = self.failure_owners.get_mut(file) {
            owners.retain(|_, owner| owner.runner != RunnerKind::Cargo);
            if owners.is_empty() {
                self.failure_owners.remove(file);
            }
        }
    }

    pub(crate) fn apply_from_runner(&mut self, epoch: u64, event: &TestEvent, runner: RunnerKind) {
        let publish_coverage = self.coverage.running;
        if !self.apply(epoch, event) {
            return;
        }
        let Some(last) = &self.last else {
            return;
        };
        if matches!(event, TestEvent::Completed { .. })
            && let Some(result) = self.pending_coverage.take()
            && publish_coverage
        {
            self.coverage.replace(result, runner, &last.scope);
        }
        let owner = FailureOwner {
            package_dir: last.package_dir.clone(),
            runner,
        };
        match event {
            TestEvent::Started { file, names } if !names.is_empty() => {
                let failed = runner == RunnerKind::Playwright
                    && self
                        .tree
                        .file(file)
                        .is_some_and(|file| has_failed_node(&file.children, names));
                self.record_failure(file, names, failed, &owner);
            }
            TestEvent::Finished { file, test } if !test.names.is_empty() => {
                let failed = if runner == RunnerKind::Playwright {
                    self.tree
                        .file(file)
                        .is_some_and(|file| has_failed_node(&file.children, &test.names))
                } else {
                    test.status == Status::Failed
                };
                self.record_failure(file, &test.names, failed, &owner);
            }
            TestEvent::FileFinished { file, failed, .. } => {
                self.record_failure(file, &[], *failed, &owner);
            }
            TestEvent::Completed {
                report: Some(report),
                ..
            } => {
                let project_limited = last.project_selection().is_some();
                if project_limited && !report.partial {
                    self.failure_owners.retain(|file, owners| {
                        if file.starts_with(&owner.package_dir)
                            && (report.all_files
                                || report.files.iter().any(|entry| entry.path == *file))
                        {
                            let node = self.tree.file(file);
                            owners.retain(|names, previous| {
                                previous.runner != owner.runner
                                    || previous.package_dir != owner.package_dir
                                    || names.is_empty()
                                    || node
                                        .is_some_and(|file| has_failed_node(&file.children, names))
                            });
                        }
                        !owners.is_empty()
                    });
                } else if report.all_files {
                    let paths: HashSet<_> = report.files.iter().map(|file| &file.path).collect();
                    self.failure_owners.retain(|file, _| paths.contains(file));
                }
                for file in &report.files {
                    if !report.partial && !project_limited {
                        self.failure_owners.remove(&file.path);
                    }
                    self.record_failure(&file.path, &[], file.failed, &owner);
                    for test in file.tests.iter().filter(|test| !test.names.is_empty()) {
                        let failed = if project_limited {
                            self.tree
                                .file(&file.path)
                                .is_some_and(|node| has_failed_node(&node.children, &test.names))
                        } else {
                            test.status == Status::Failed
                        };
                        self.record_failure(&file.path, &test.names, failed, &owner);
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

    pub(crate) fn output_revision(&self) -> u64 {
        self.output_revision
    }

    fn finish_invocation_output(&mut self) {
        self.run_output
            .finish(RUN_OUTPUT_LIMIT, &mut self.remaining_output);
        for file in self.invocation_files.drain(..) {
            if let Some(console) = self.file_output.get_mut(&file) {
                console.finish(FILE_OUTPUT_LIMIT, &mut self.remaining_output);
            }
        }
    }

    fn append_node_output(&mut self, file: &Path, names: &[String], text: &str) -> bool {
        if text.is_empty() || names.is_empty() {
            return false;
        }
        let node = if let Some(node) = output_node_mut(&mut self.tree, file, names) {
            node
        } else {
            // The tree also accepts console records before a test has been listed or started.
            self.tree.apply(&TestEvent::TestOutput {
                file: file.to_owned(),
                names: names.to_vec(),
                stderr: false,
                text: String::new(),
            });
            self.rows_dirty = true;
            output_node_mut(&mut self.tree, file, names).expect("test output creates its node")
        };
        if node.output.len() > 1 {
            return false;
        }
        if node.output.is_empty() {
            node.output.push(String::new());
        }
        let before = node.output[0].len();
        let available = self.remaining_output;
        let truncated = !append_text(
            &mut node.output[0],
            text,
            NODE_OUTPUT_LIMIT,
            &mut self.remaining_output,
        );
        if truncated {
            if text.len() > available && available < NODE_OUTPUT_LIMIT.saturating_sub(before) {
                self.run_truncated = true;
            }
            // The second slot marks truncation without storing a copy of the notice.
            node.output.push(String::new());
        }
        truncated || before != node.output[0].len()
    }

    pub fn apply(&mut self, epoch: u64, event: &TestEvent) -> bool {
        if !self.accepts(epoch) {
            return false;
        }
        let output_changed = match event {
            TestEvent::InvocationStarted { files } => {
                self.finish_invocation_output();
                self.invocation_files.clone_from(files);
                self.jest_all |= files.is_empty()
                    && self
                        .last
                        .as_ref()
                        .is_some_and(|run| run.scope == Scope::All);
                for file in files {
                    if let Some(previous) =
                        self.file_output.insert(file.clone(), Console::default())
                    {
                        self.remaining_output += previous.text.len();
                    }
                }
                true
            }
            TestEvent::InvocationEnded => {
                self.finish_invocation_output();
                true
            }
            TestEvent::Output { stderr, bytes } => {
                let mut changed = self.run_output.append_bytes(
                    *stderr,
                    bytes,
                    RUN_OUTPUT_LIMIT,
                    &mut self.remaining_output,
                );
                for file in &self.invocation_files {
                    changed |= self
                        .file_output
                        .get_mut(file)
                        .expect("started invocation")
                        .append_bytes(
                            *stderr,
                            bytes,
                            FILE_OUTPUT_LIMIT,
                            &mut self.remaining_output,
                        );
                }
                changed
            }
            TestEvent::TestOutput {
                file, names, text, ..
            } => self.append_node_output(file, names, text),
            // The worker forwards coverage separately with the file stamps.
            TestEvent::Coverage(_) => false,
            TestEvent::Projects(names) => {
                self.projects.clone_from(names);
                false
            }
            _ => {
                if let TestEvent::Started { file, names } = event
                    && let Some(node) = output_node_mut(&mut self.tree, file, names)
                {
                    self.remaining_output += node.output.first().map_or(0, String::len);
                }
                let selection = self.last.as_ref().and_then(LastRun::project_selection);
                self.tree.apply_with_project_selection(event, selection);
                self.rows_dirty = true;
                true
            }
        };
        if let TestEvent::Completed { report, .. } = event {
            self.running = false;
            self.coverage.running = false;
            if report.is_some() {
                let retained = self.run_output.text.len()
                    + self
                        .file_output
                        .values()
                        .map(|file| file.text.len())
                        .sum::<usize>()
                    + self
                        .tree
                        .files
                        .iter()
                        .map(|file| node_output_bytes(&file.children))
                        .sum::<usize>();
                self.remaining_output = TOTAL_OUTPUT_LIMIT - retained;
            }
            self.finish_invocation_output();
        }
        self.output_revision += u64::from(output_changed);
        true
    }

    pub fn stop(&mut self) {
        self.pending_coverage = None;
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
            if !self.rows.expanded().contains(key) {
                self.rows.toggle(key);
            }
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
        let mut children = Vec::new();
        let mut cargo_groups = BTreeMap::<_, Vec<Node<ResultRow>>>::new();
        for (index, file) in self.tree.files.iter().enumerate() {
            let cargo = self.cargo_files.get(&file.path);
            let group = cargo.map(CargoFile::group);
            let file_query = if let Some((part, label)) = &group {
                key.push(part.clone());
                if name_matches(label, query) {
                    ""
                } else {
                    query
                }
            } else {
                query
            };
            let part = file.path.to_string_lossy().into_owned();
            key.push(part.clone());
            let mut indices = vec![index];
            let test_rows = result_children(
                &file.children,
                &mut indices,
                &mut key,
                &mut branches,
                file_query,
            );
            if !test_rows.is_empty() {
                branches.insert(key.clone());
            }
            key.pop();
            if group.is_some() {
                key.pop();
            }
            let name = cargo.map_or_else(
                || {
                    file.path
                        .file_name()
                        .unwrap_or(file.path.as_os_str())
                        .to_string_lossy()
                        .into_owned()
                },
                |file| file.relative.clone(),
            );
            if !test_rows.is_empty() || name_matches(&name, file_query) {
                let row = Node {
                    part,
                    value: ResultRow {
                        kind: RowKind::File,
                        name,
                        status: file.status,
                        duration_ms: None,
                        line: Some(1),
                        indices,
                        project: None,
                    },
                    expandable: !test_rows.is_empty(),
                    children: Some(test_rows),
                };
                if let Some(group) = group {
                    cargo_groups.entry(group).or_default().push(row);
                } else {
                    children.push(row);
                }
            }
        }
        children.extend(cargo_groups.into_iter().map(|((part, name), files)| {
            branches.insert(vec!["results".into(), part.clone()]);
            let status = [
                Status::Running,
                Status::Failed,
                Status::Passed,
                Status::Skipped,
                Status::Todo,
            ]
            .into_iter()
            .find(|status| files.iter().any(|file| file.value.status == *status))
            .unwrap_or(Status::Unknown);
            Node {
                part,
                value: ResultRow {
                    name,
                    kind: RowKind::CargoTarget,
                    status,
                    duration_ms: None,
                    line: None,
                    indices: Vec::new(),
                    project: None,
                },
                expandable: true,
                children: Some(files),
            }
        }));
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
                    project: None,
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

    pub(crate) fn source_chain(&self, row: &ResultRow) -> Option<Vec<String>> {
        let (&file, indices) = row.indices.split_first()?;
        let mut children = &self.tree.files.get(file)?.children;
        let mut chain = Vec::with_capacity(indices.len());
        for &index in indices {
            let node = children.get(index)?;
            chain.push(node.name.clone());
            children = &node.children;
        }
        Some(chain)
    }

    pub(crate) fn has_concrete_result_title(&self, row: &ResultRow) -> bool {
        if !matches!(row.kind, RowKind::Test | RowKind::Project) {
            return false;
        }
        let Some((&file, indices)) = row.indices.split_first() else {
            return false;
        };
        let mut children = self.tree.files[file].children.as_slice();
        let mut concrete = false;
        for &index in indices {
            let node = &children[index];
            concrete = !node.dynamic;
            children = &node.children;
        }
        concrete
    }

    pub(crate) fn scope_for_result(&self, row: &ResultRow) -> Option<Scope> {
        let file = self.file_for(row)?;
        let mut chain = self.source_chain(row)?;
        if self.cargo_files.contains_key(file) && !chain.is_empty() {
            return Some(Scope::Test {
                file: file.to_owned(),
                names: chain,
            });
        }
        if self.listings.contains_key(file) {
            return Some(self.scope_for(file, &chain, row.line));
        }
        // A report can contain tests from files never opened in the editor.
        // Their reported titles are concrete, even if produced dynamically.
        Some(match row.kind {
            RowKind::Test | RowKind::Project => Scope::Test {
                file: file.to_owned(),
                names: chain,
            },
            RowKind::Suite => {
                let (&file_index, indices) = row.indices.split_first()?;
                let mut children = &self.tree.files.get(file_index)?.children;
                for &index in indices {
                    children = &children.get(index)?.children;
                }
                let mut tests = Vec::new();
                result_leaves(file, children, &mut chain, &mut tests);
                if tests.is_empty() {
                    Scope::File(file.to_owned())
                } else {
                    Scope::Failed(tests)
                }
            }
            RowKind::File => Scope::File(file.to_owned()),
            RowKind::Root | RowKind::CargoTarget => return None,
        })
    }

    pub fn output_for(&self, key: &Key) -> OutputView {
        let Some(row) = self.visible_rows().get(key) else {
            return OutputView::default();
        };
        if matches!(row.kind, RowKind::Root | RowKind::CargoTarget) {
            return OutputView {
                failures: Vec::new(),
                console: self.run_output.display(self.run_truncated),
                attachments: Vec::new(),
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
                        stack: Vec::new(),
                    })
                    .collect(),
                console: self.run_output.display(self.run_truncated),
                attachments: Vec::new(),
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
        let console = if let Some(console) = self.file_output.get(&file.path) {
            console.display(false)
        } else if self.jest_all {
            self.run_output.display(self.run_truncated)
        } else {
            display_console(
                node.output.first().cloned().unwrap_or_default(),
                node.output.len() > 1,
            )
        };
        let project = row
            .project
            .as_ref()
            .and_then(|name| node.projects.iter().find(|project| &project.name == name));
        OutputView {
            failures: project
                .map_or(&node.failures, |project| &project.failures)
                .clone(),
            console,
            attachments: match project {
                Some(project) => project.attachments.clone(),
                None => node
                    .projects
                    .iter()
                    .flat_map(|project| project.attachments.clone())
                    .collect(),
            },
        }
    }
}

fn node_output_bytes(nodes: &[TreeNode]) -> usize {
    nodes
        .iter()
        .map(|node| node.output.first().map_or(0, String::len) + node_output_bytes(&node.children))
        .sum()
}

fn clear_node_output(nodes: &mut [TreeNode]) {
    for node in nodes {
        node.output.clear();
        clear_node_output(&mut node.children);
    }
}

fn output_node_mut<'a>(
    tree: &'a mut TestTree,
    file: &Path,
    names: &[String],
) -> Option<&'a mut TreeNode> {
    let mut children = &mut tree
        .files
        .iter_mut()
        .find(|entry| entry.path == file)?
        .children;
    let (leaf, parents) = names.split_last()?;
    for name in parents {
        children = &mut children
            .iter_mut()
            .find(|node| node.kind == NodeKind::Suite && node.name == *name)?
            .children;
    }
    children
        .iter_mut()
        .find(|node| node.kind == NodeKind::Test && node.name == *leaf)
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
            let mut children = result_children(&node.children, indices, key, branches, query);
            if kind == RowKind::Test && node.projects.len() > 1 {
                children.extend(
                    node.projects
                        .iter()
                        .filter(|project| {
                            name_matches(&node.name, query) || name_matches(&project.name, query)
                        })
                        .map(|project| Node {
                            part: format!("project:{}", project.name),
                            value: ResultRow {
                                kind: RowKind::Project,
                                name: project.name.clone(),
                                status: project.status,
                                duration_ms: project.duration_ms,
                                line: node.line,
                                indices: indices.clone(),
                                project: Some(project.name.clone()),
                            },
                            expandable: false,
                            children: None,
                        }),
                );
            }
            if !children.is_empty()
                && (kind != RowKind::Test || node.status == Status::Failed || !query.is_empty())
            {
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
                    project: None,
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

fn result_leaves(
    file: &Path,
    nodes: &[TreeNode],
    names: &mut Vec<String>,
    tests: &mut Vec<(PathBuf, Vec<String>)>,
) {
    for node in nodes {
        names.push(node.name.clone());
        match node.kind {
            NodeKind::Suite => result_leaves(file, &node.children, names, tests),
            NodeKind::Test => tests.push((file.to_owned(), names.clone())),
        }
        names.pop();
    }
}

fn name_matches(name: &str, query: &str) -> bool {
    query.is_empty() || name.to_lowercase().contains(query)
}

pub fn package_dir_for(file: &Path, root: &Path) -> Option<PathBuf> {
    if file.extension().is_some_and(|ext| ext == "rs") {
        return tempest_test::detect_cargo(root, file, "".as_ref())
            .ok()
            .flatten()
            .map(|runner| runner.package_dir);
    }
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

fn collect_failing_projects(nodes: &[TreeNode], names: &[String], projects: &mut BTreeSet<String>) {
    let Some((name, descendants)) = names.split_first() else {
        return;
    };
    for node in nodes.iter().filter(|node| node.name == *name) {
        if descendants.is_empty() {
            projects.extend(node.projects.iter().filter_map(|project| {
                (project.status == Status::Failed).then(|| project.name.clone())
            }));
        } else {
            collect_failing_projects(&node.children, descendants, projects);
        }
    }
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

    #[test]
    fn project_names_are_recorded_for_the_current_package_and_epoch() {
        let mut state = TestRuns::default();
        let epoch = begin(&mut state);
        assert!(state.apply(epoch, &TestEvent::Projects(names(&["chrome", "webkit"]))));
        assert_eq!(state.projects, ["chrome", "webkit"]);
        let next = state.begin(LastRun {
            package_dir: "/other".into(),
            scope: Scope::All,
            options: Default::default(),
            coverage: false,
        });
        assert!(!state.apply(epoch, &TestEvent::Projects(names(&["stale"]))));
        assert!(state.projects.is_empty());
        assert!(state.apply(next, &TestEvent::Projects(names(&["node"]))));
        assert_eq!(state.projects, ["node"]);
    }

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
            options: Default::default(),
            coverage: false,
        })
    }

    #[test]
    fn a_project_limited_run_keeps_the_other_projects_failures_and_attachments() {
        let mut state = listed(SOURCE);
        let epoch = begin(&mut state);
        let read = |entries: serde_json::Value| {
            tempest_test::parse_report(
                serde_json::json!({"testResults": [{
                    "name": FILE, "status": "passed", "assertionResults": entries,
                }]})
                .to_string()
                .as_bytes(),
            )
            .unwrap()
        };
        let firefox = serde_json::json!({
            "ancestorTitles": ["math"], "title": "adds", "status": "passed", "project": "firefox"
        });
        let complete = |state: &mut TestRuns, epoch, report| {
            state.apply_from_runner(
                epoch,
                &TestEvent::Completed {
                    report: Some(report),
                    code: Some(0),
                    signal: None,
                },
                RunnerKind::Playwright,
            );
        };
        complete(
            &mut state,
            epoch,
            read(serde_json::json!([
                {
                    "ancestorTitles": ["math"], "title": "adds", "status": "failed",
                    "project": "chromium", "failureMessages": ["failed"],
                    "attachments": [{"name": "trace", "contentType": "application/zip", "path": "/project/trace.zip"}]
                },
                firefox,
            ])),
        );
        assert_eq!(
            state.playwright_failure_groups(&[])[0].projects,
            ["chromium"]
        );

        let mut request = state.last.clone().unwrap();
        request.options.projects = vec!["firefox".into()];
        let epoch = state.begin(request);
        let report = read(serde_json::json!([firefox]));
        state.apply_from_runner(
            epoch,
            &TestEvent::Started {
                file: FILE.into(),
                names: names(&["math", "adds"]),
            },
            RunnerKind::Playwright,
        );
        state.apply_from_runner(
            epoch,
            &TestEvent::Finished {
                file: FILE.into(),
                test: report.files[0].tests[0].clone(),
            },
            RunnerKind::Playwright,
        );
        complete(&mut state, epoch, report);

        assert_eq!(
            state.playwright_failure_groups(&[]),
            [PlaywrightFailureGroup {
                projects: vec!["chromium".into()],
                tests: vec![(FILE.into(), names(&["math", "adds"]))],
            }]
        );
        let leaf = &state.tree.file(Path::new(FILE)).unwrap().children[0].children[0];
        assert_eq!(leaf.status, Status::Failed);
        assert_eq!(
            leaf.projects[0].attachments[0].path,
            Path::new("/project/trace.zip")
        );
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
                    projects: Vec::new(),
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

    fn playwright_outcome(name: &str, status: Status) -> tempest_test::ProjectOutcome {
        tempest_test::ProjectOutcome {
            name: name.into(),
            status,
            duration_ms: Some(12),
            failures: if status == Status::Failed {
                vec![Failure {
                    message: format!("{name} failed"),
                    location: None,
                    stack: Vec::new(),
                }]
            } else {
                Vec::new()
            },
            attachments: vec![Attachment {
                name: "screenshot".into(),
                content_type: "image/png".into(),
                path: format!("/p/{name}.png").into(),
            }],
        }
    }

    fn playwright_leaf(projects: Vec<tempest_test::ProjectOutcome>) -> TestRuns {
        let mut state = TestRuns::default();
        let epoch = begin(&mut state);
        let failed = projects
            .iter()
            .any(|project| project.status == Status::Failed);
        state.apply_from_runner(
            epoch,
            &TestEvent::Finished {
                file: FILE.into(),
                test: tempest_test::TestReport {
                    names: names(&["adds"]),
                    status: if failed {
                        Status::Failed
                    } else {
                        Status::Passed
                    },
                    line: Some(2),
                    duration_ms: Some(12),
                    failures: projects
                        .iter()
                        .flat_map(|project| project.failures.clone())
                        .collect(),
                    projects,
                },
            },
            RunnerKind::Playwright,
        );
        state.flush_rows();
        state
    }

    #[test]
    fn project_rows_appear_only_when_more_than_one_project_ran() {
        let one = playwright_leaf(vec![playwright_outcome("chromium", Status::Failed)]);
        assert!(
            one.rows
                .get(&result_key(&["adds", "project:chromium"]))
                .is_none()
        );
        assert_eq!(one.output_for(&result_key(&["adds"])).attachments.len(), 1);
        let two = playwright_leaf(vec![
            playwright_outcome("chromium", Status::Passed),
            playwright_outcome("webkit", Status::Passed),
        ]);
        assert!(
            two.rows
                .get(&result_key(&["adds", "project:chromium"]))
                .is_some()
        );
        assert!(
            two.rows
                .get(&result_key(&["adds", "project:webkit"]))
                .is_some()
        );
    }

    #[test]
    fn project_rows_start_collapsed_unless_the_leaf_failed() {
        for status in [Status::Passed, Status::Failed] {
            let state = playwright_leaf(vec![
                playwright_outcome("chromium", Status::Passed),
                playwright_outcome("webkit", status),
            ]);
            assert_eq!(
                state.rows.expanded().contains(&result_key(&["adds"])),
                status == Status::Failed
            );
        }
    }

    #[test]
    fn a_project_row_reports_its_own_failures_and_attachments() {
        let state = playwright_leaf(vec![
            playwright_outcome("chromium", Status::Failed),
            playwright_outcome("webkit", Status::Failed),
        ]);
        let output = state.output_for(&result_key(&["adds", "project:webkit"]));
        assert_eq!(output.failures[0].message, "webkit failed");
        assert_eq!(output.failures.len(), 1);
        assert_eq!(output.attachments[0].path, Path::new("/p/webkit.png"));
        assert_eq!(output.attachments.len(), 1);
    }

    #[test]
    fn a_project_row_keeps_the_leafs_source_chain() {
        let state = playwright_leaf(vec![
            playwright_outcome("chromium", Status::Passed),
            playwright_outcome("webkit", Status::Failed),
        ]);
        let leaf = state.rows.get(&result_key(&["adds"])).unwrap();
        let project = state
            .rows
            .get(&result_key(&["adds", "project:webkit"]))
            .unwrap();
        assert_eq!(project.kind, RowKind::Project);
        assert_eq!(state.source_chain(project), Some(names(&["adds"])));
        assert_eq!(
            state.scope_for_result(project),
            state.scope_for_result(leaf)
        );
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
            projects: Vec::new(),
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
            stack: Vec::new(),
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
                    projects: Vec::new(),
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
                attachments: Vec::new(),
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
            options: Default::default(),
            coverage: false,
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
    fn node_output_is_bounded_and_marks_truncation() {
        let mut state = listed(SOURCE);
        let epoch = begin(&mut state);
        let key = result_key(&["math", "adds"]);
        for _ in 0..4 {
            state.apply(
                epoch,
                &TestEvent::TestOutput {
                    file: FILE.into(),
                    names: names(&["math", "adds"]),
                    stderr: false,
                    text: "é".repeat(8192),
                },
            );
        }
        state.flush_rows();
        let output = state.output_for(&key);
        assert!(
            output.console.len() < 65536,
            "retained {} bytes",
            output.console.len()
        );
        assert!(output.console.ends_with("\n[Output truncated]"));
    }

    #[test]
    fn file_and_run_output_are_bounded_and_mark_truncation() {
        let mut state = listed(SOURCE);
        let epoch = begin(&mut state);
        state.apply(
            epoch,
            &TestEvent::InvocationStarted {
                files: vec![FILE.into()],
            },
        );
        for _ in 0..12 {
            state.apply(
                epoch,
                &TestEvent::Output {
                    stderr: false,
                    bytes: vec![b'x'; 65536],
                },
            );
        }
        state.apply(epoch, &TestEvent::InvocationEnded);
        state.flush_rows();
        for (key, bound) in [
            (result_key(&["math", "adds"]), 131072),
            (names(&["results"]), 524288),
        ] {
            let output = state.output_for(&key);
            assert!(
                output.console.len() < bound,
                "retained {} bytes",
                output.console.len()
            );
            assert!(output.console.ends_with("\n[Output truncated]"));
        }
    }

    #[test]
    fn streamed_output_decodes_split_and_invalid_utf8() {
        let mut state = listed(SOURCE);
        let epoch = begin(&mut state);
        let key = names(&["results"]);
        state.flush_rows();
        let append = |state: &mut TestRuns, bytes: &[u8]| {
            state.apply(
                epoch,
                &TestEvent::Output {
                    stderr: false,
                    bytes: bytes.to_vec(),
                },
            );
        };
        append(&mut state, &[0xc3]);
        assert_eq!(state.output_for(&key).console, "");
        append(&mut state, &[0xa9, 0xe2, 0x82, b'!']);
        assert_eq!(state.output_for(&key).console, "é�!");
        append(&mut state, &[0xe2, 0x82]);
        state.apply(epoch, &TestEvent::InvocationEnded);
        assert_eq!(state.output_for(&key).console, "é�!�");
    }

    #[test]
    fn output_shares_a_retention_budget_across_files() {
        let mut state = listed(SOURCE);
        let epoch = begin(&mut state);
        let files = (0..16)
            .map(|i| PathBuf::from(format!("/project/{i}.test.js")))
            .collect();
        state.apply(epoch, &TestEvent::InvocationStarted { files });
        state.apply(
            epoch,
            &TestEvent::Output {
                stderr: false,
                bytes: vec![b'x'; FILE_OUTPUT_LIMIT],
            },
        );
        let retained = state.run_output.text.len()
            + state
                .file_output
                .values()
                .map(|console| console.text.len())
                .sum::<usize>();
        assert_eq!(retained, TOTAL_OUTPUT_LIMIT);
        assert!(state.file_output.values().any(|console| console.truncated));
    }

    #[test]
    fn rerun_reclaims_the_budget_of_the_previous_node_output() {
        let mut state = listed(SOURCE);
        let epoch = begin(&mut state);
        let file = PathBuf::from(FILE);
        let names = names(&["math", "adds"]);
        let event = TestEvent::TestOutput {
            file: file.clone(),
            names: names.clone(),
            stderr: false,
            text: "x".repeat(NODE_OUTPUT_LIMIT),
        };
        state.apply(epoch, &event);
        assert_eq!(
            state.remaining_output,
            TOTAL_OUTPUT_LIMIT - NODE_OUTPUT_LIMIT
        );
        let rerun = begin(&mut state);
        assert_eq!(state.remaining_output, TOTAL_OUTPUT_LIMIT);
        state.apply(rerun, &event);
        state.apply(rerun, &TestEvent::Started { file, names });
        assert_eq!(state.remaining_output, TOTAL_OUTPUT_LIMIT);
        state.apply(rerun, &event);
        assert_eq!(
            state.remaining_output,
            TOTAL_OUTPUT_LIMIT - NODE_OUTPUT_LIMIT
        );
    }

    #[test]
    fn a_rerun_after_a_full_budget_still_keeps_new_output() {
        let mut state = listed(SOURCE);
        let epoch = begin(&mut state);
        for i in 0..(TOTAL_OUTPUT_LIMIT / NODE_OUTPUT_LIMIT) {
            state.apply(
                epoch,
                &TestEvent::TestOutput {
                    file: FILE.into(),
                    names: names(&["bulk", &i.to_string()]),
                    stderr: false,
                    text: "x".repeat(NODE_OUTPUT_LIMIT),
                },
            );
        }
        let rerun = begin(&mut state);
        state.apply(
            rerun,
            &TestEvent::Output {
                stderr: false,
                bytes: b"run log\n".to_vec(),
            },
        );
        state.apply(
            rerun,
            &TestEvent::Started {
                file: FILE.into(),
                names: names(&["math", "adds"]),
            },
        );
        state.apply(
            rerun,
            &TestEvent::TestOutput {
                file: FILE.into(),
                names: names(&["math", "adds"]),
                stderr: false,
                text: "hello".into(),
            },
        );
        state.flush_rows();
        assert_eq!(
            (
                state.output_for(&names(&["results"])).console,
                state.output_for(&result_key(&["math", "adds"])).console,
            ),
            ("run log\n".into(), "hello".into()),
        );
    }

    #[test]
    fn interleaved_output_decodes_utf8_per_stream() {
        let mut state = listed(SOURCE);
        let epoch = begin(&mut state);
        state.apply(
            epoch,
            &TestEvent::InvocationStarted {
                files: vec![FILE.into()],
            },
        );
        for (stderr, bytes) in [(false, 0xc3), (true, b'!'), (false, 0xa9)] {
            state.apply(
                epoch,
                &TestEvent::Output {
                    stderr,
                    bytes: vec![bytes],
                },
            );
        }
        state.apply(epoch, &TestEvent::InvocationEnded);
        state.flush_rows();
        assert_eq!(
            (
                state.output_for(&names(&["results"])).console,
                state.output_for(&result_key(&["math", "adds"])).console,
            ),
            ("!é".into(), "!é".into()),
        );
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
                projects: Vec::new(),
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

    #[test]
    fn project_frames_are_under_the_root_and_outside_node_modules() {
        let root = Path::new("/project");
        for (file, expected) in [
            ("/project/src/helper.ts", true),
            ("/project-other/test.ts", false),
            ("/project/../elsewhere.ts", false),
            ("/project/node_modules/mocha/runner.js", false),
            ("src/helper.ts", false),
        ] {
            let frame = StackLine {
                text: file.into(),
                location: Some(tempest_test::Location {
                    file: file.into(),
                    line: 1,
                    column: Some(1),
                }),
            };
            assert_eq!(project_frame(root, &frame), expected, "{file}");
        }
        assert!(!project_frame(
            root,
            &StackLine {
                text: "at <anonymous>".into(),
                location: None
            }
        ));
    }

    #[test]
    fn unnamed_single_and_three_project_runs_show_rows_only_for_many() {
        // A Playwright config without `projects` reports one project named "".
        for runs in [Vec::new(), vec![playwright_outcome("", Status::Failed)]] {
            let state = playwright_leaf(runs);
            assert!(state.rows.get(&result_key(&["adds"])).is_some());
            assert!(state.rows.get(&result_key(&["adds", "project:"])).is_none());
            assert!(
                state.rows.rows().iter().all(|row| row
                    .key
                    .last()
                    .is_none_or(|part| !part.starts_with("project:"))),
                "no project child rows"
            );
        }
        let state = playwright_leaf(vec![
            playwright_outcome("chromium", Status::Passed),
            playwright_outcome("firefox", Status::Passed),
            playwright_outcome("webkit", Status::Failed),
        ]);
        for name in ["chromium", "firefox", "webkit"] {
            assert!(
                state
                    .rows
                    .get(&result_key(&["adds", &format!("project:{name}")]))
                    .is_some(),
                "{name}"
            );
        }
        let output = state.output_for(&result_key(&["adds", "project:webkit"]));
        assert_eq!(output.failures[0].message, "webkit failed");
    }
}

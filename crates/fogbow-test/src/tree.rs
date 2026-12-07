use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use crate::{
    Coverage, ProjectOutcome, Report, TestReport,
    report::{merge_projects, summarize_projects},
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Status {
    Unknown,
    Running,
    Passed,
    Failed,
    Skipped,
    Todo,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NodeKind {
    Suite,
    Test,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Location {
    pub file: PathBuf,
    pub line: u32,
    pub column: Option<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StackLine {
    pub text: String,
    pub location: Option<Location>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    pub message: String,
    pub location: Option<Location>,
    pub stack: Vec<StackLine>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TestNode {
    pub kind: NodeKind,
    pub name: Option<String>,
    pub dynamic: bool,
    pub modifier: Option<Modifier>,
    pub line: u32,
    pub children: Vec<TestNode>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Modifier {
    Only,
    Skip,
    Todo,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TreeNode {
    pub kind: NodeKind,
    pub name: String,
    pub dynamic: bool,
    pub status: Status,
    pub line: Option<u32>,
    pub duration_ms: Option<u64>,
    pub failures: Vec<Failure>,
    pub projects: Vec<ProjectOutcome>,
    pub output: Vec<String>,
    pub children: Vec<TreeNode>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FileNode {
    pub path: PathBuf,
    pub status: Status,
    pub failed: bool,
    pub message: Option<String>,
    pub children: Vec<TreeNode>,
}

/// A result tree keyed by canonical file paths and test name chains.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TestTree {
    pub files: Vec<FileNode>,
    pub complete: bool,
    project_results_in_run: HashMap<PathBuf, HashSet<Vec<String>>>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TestEvent {
    Projects(Vec<String>),
    Started {
        file: PathBuf,
        names: Vec<String>,
    },
    Finished {
        file: PathBuf,
        test: TestReport,
    },
    FileFinished {
        file: PathBuf,
        failed: bool,
        message: Option<String>,
    },
    Output {
        stderr: bool,
        bytes: Vec<u8>,
    },
    TestOutput {
        file: PathBuf,
        names: Vec<String>,
        stderr: bool,
        text: String,
    },
    Coverage(Coverage),
    Completed {
        report: Option<Report>,
        code: Option<i32>,
        signal: Option<i32>,
    },
    /// Selected files for this process. Empty for unscoped invocations.
    InvocationStarted {
        files: Vec<PathBuf>,
    },
    InvocationEnded,
    /// A runner announced a file or target before reporting its tests.
    FileStarted {
        file: PathBuf,
    },
    /// A Cargo harness reported results for this source file.
    CargoTarget {
        file: PathBuf,
        source: PathBuf,
        label: Option<String>,
    },
}

impl TestTree {
    pub fn new() -> Self {
        Self::default()
    }

    /// Replace one canonical file's listing while reconciling existing results.
    pub fn set_listed(&mut self, file: &Path, nodes: &[TestNode]) {
        self.replace_listing(file, nodes, None);
    }

    /// Keep runtime-only Cargo results, such as doctests and macro expansions, after discovery.
    pub fn set_cargo_listed(&mut self, file: &Path, nodes: &[TestNode], previous: &[TestNode]) {
        self.replace_listing(file, nodes, Some(previous));
    }

    fn replace_listing(&mut self, file: &Path, nodes: &[TestNode], known: Option<&[TestNode]>) {
        let python = is_python(file);
        let file = self.file_mut(file);
        file.children = relist(nodes, std::mem::take(&mut file.children), python, known);
        file.derive_status();
    }

    pub fn apply(&mut self, event: &TestEvent) {
        self.apply_with_project_selection(event, None);
    }

    /// Retain outcomes outside a Playwright project selection. An empty selection here
    /// means the partial run carries per-test project groups in its scope.
    pub fn apply_with_project_selection(
        &mut self,
        event: &TestEvent,
        selection: Option<(&Path, &[String])>,
    ) {
        match event {
            TestEvent::Started { file, names } => {
                let has_project_result = self
                    .project_results_in_run
                    .get(file)
                    .is_some_and(|results| results.contains(names));
                let python = is_python(file);
                let file = self.file_mut(file);
                if let Some(node) = ensure_chain(&mut file.children, names, python) {
                    if !has_project_result && selection.is_none() {
                        node.projects.clear();
                        node.status = Status::Running;
                        node.duration_ms = None;
                    } else if node.status != Status::Failed {
                        node.status = Status::Running;
                    }
                    node.output.clear();
                }
                file.derive_status();
            }
            TestEvent::Finished { file, test } => {
                let merge = !test.projects.is_empty()
                    && !self
                        .project_results_in_run
                        .entry(file.clone())
                        .or_default()
                        .insert(test.names.clone());
                let python = is_python(file);
                let file = self.file_mut(file);
                apply_test(
                    &mut file.children,
                    test,
                    merge || selection.is_some(),
                    python,
                );
                file.derive_status();
            }
            TestEvent::TestOutput {
                file, names, text, ..
            } => {
                if let Some(node) =
                    ensure_chain(&mut self.file_mut(file).children, names, is_python(file))
                {
                    node.output.push(text.clone());
                }
            }
            TestEvent::FileFinished {
                file,
                failed,
                message,
            } => {
                let file = self.file_mut(file);
                file.failed = *failed;
                file.message.clone_from(message);
                file.derive_status();
            }
            TestEvent::Output { .. }
            | TestEvent::Coverage(_)
            | TestEvent::Projects(_)
            | TestEvent::InvocationStarted { .. }
            | TestEvent::InvocationEnded => {}
            TestEvent::Completed { report, .. } => {
                self.complete = report.is_some();
                self.project_results_in_run.clear();
                if let Some(report) = report {
                    if let Some((package, projects)) = selection.filter(|_| !report.partial) {
                        for file in &mut self.files {
                            if file.path.starts_with(package)
                                && (report.all_files
                                    || report.files.iter().any(|entry| entry.path == file.path))
                            {
                                clear_project_results(&mut file.children, projects);
                                file.derive_status();
                            }
                        }
                    } else if report.all_files {
                        let reported: HashSet<_> =
                            report.files.iter().map(|file| &file.path).collect();
                        for file in &mut self.files {
                            if !reported.contains(&file.path) {
                                file.failed = false;
                                file.message = None;
                                reset_results(&mut file.children);
                                file.derive_status();
                            }
                        }
                    }
                    for entry in &report.files {
                        let python = is_python(&entry.path);
                        let file = self.file_mut(&entry.path);
                        file.failed = entry.failed;
                        file.message.clone_from(&entry.message);
                        if report.partial || selection.is_some() {
                            for test in &entry.tests {
                                apply_test(&mut file.children, test, selection.is_some(), python);
                            }
                        } else {
                            let mut children = Vec::new();
                            for test in &entry.tests {
                                apply_test(&mut children, test, false, python);
                            }
                            restore_listing(&mut children, &mut file.children);
                            file.children = children;
                        }
                        file.derive_status();
                    }
                }
                if report.is_none() || selection.is_some() {
                    for file in &mut self.files {
                        clear_running(&mut file.children);
                        file.derive_status();
                    }
                }
            }
            TestEvent::FileStarted { file } => {
                self.file_mut(file).status = Status::Running;
            }
            TestEvent::CargoTarget { .. } => {}
        }
    }

    pub fn failed(&self) -> Vec<(PathBuf, Vec<String>)> {
        let mut failed = Vec::new();
        for file in &self.files {
            let previous_len = failed.len();
            collect_failed(&file.children, &file.path, &mut Vec::new(), &mut failed);
            if file.failed && failed.len() == previous_len {
                failed.push((file.path.clone(), Vec::new()));
            }
        }
        failed
    }

    pub fn file(&self, path: &Path) -> Option<&FileNode> {
        self.files.iter().find(|file| file.path == path)
    }

    fn file_mut(&mut self, path: &Path) -> &mut FileNode {
        if let Some(index) = self.files.iter().position(|file| file.path == path) {
            return &mut self.files[index];
        }
        self.files.push(FileNode {
            path: path.to_owned(),
            failed: false,
            status: Status::Unknown,
            message: None,
            children: Vec::new(),
        });
        self.files.last_mut().expect("file was just inserted")
    }
}

impl FileNode {
    fn derive_status(&mut self) {
        let status = derive_status(&mut self.children);
        self.status = if self.failed { Status::Failed } else { status };
    }
}

impl TreeNode {
    fn new(kind: NodeKind, name: String) -> Self {
        Self {
            kind,
            name,
            dynamic: false,
            status: Status::Unknown,
            line: None,
            duration_ms: None,
            failures: Vec::new(),
            projects: Vec::new(),
            output: Vec::new(),
            children: Vec::new(),
        }
    }
}

fn derive_status(children: &mut [TreeNode]) -> Status {
    for child in children
        .iter_mut()
        .filter(|node| node.kind == NodeKind::Suite)
    {
        child.status = derive_status(&mut child.children);
    }
    for status in [Status::Failed, Status::Running, Status::Passed] {
        if children.iter().any(|node| node.status == status) {
            return status;
        }
    }
    if !children.is_empty()
        && children
            .iter()
            .all(|node| matches!(node.status, Status::Skipped | Status::Todo))
    {
        Status::Skipped
    } else {
        Status::Unknown
    }
}

fn is_python(file: &Path) -> bool {
    file.extension().is_some_and(|extension| extension == "py")
}

fn parameter_case(name: &str) -> bool {
    name.starts_with('[') && name.ends_with(']')
}

fn parameter_group(node: &TreeNode) -> bool {
    node.kind == NodeKind::Suite
        && node
            .children
            .iter()
            .any(|child| parameter_case(&child.name))
}

fn relist(
    listed: &[TestNode],
    old: Vec<TreeNode>,
    python: bool,
    known: Option<&[TestNode]>,
) -> Vec<TreeNode> {
    let mut previous: Vec<_> = old.into_iter().map(Some).collect();
    let mut nodes = Vec::with_capacity(listed.len());
    for entry in listed {
        let name = entry.name.as_deref().unwrap_or("<dynamic>");
        let existing = previous.iter_mut().find(|node| {
            node.as_ref().is_some_and(|node| {
                node.name == name
                    && (node.kind == entry.kind
                        || (python && entry.kind == NodeKind::Test && parameter_group(node)))
            })
        });
        let mut node = existing
            .and_then(Option::take)
            .unwrap_or_else(|| TreeNode::new(entry.kind, name.to_owned()));
        node.line = Some(entry.line);
        node.dynamic = entry.dynamic || entry.name.is_none();
        if !(python && entry.kind == NodeKind::Test && parameter_group(&node)) {
            let known_children = known.map(|known| {
                known
                    .iter()
                    .find(|known| known.name == entry.name && known.kind == entry.kind)
                    .map_or(&[][..], |known| known.children.as_slice())
            });
            node.children = relist(&entry.children, node.children, python, known_children);
        }
        nodes.push(node);
    }
    if nodes.iter().any(|node| node.dynamic) {
        nodes.extend(previous.into_iter().flatten());
    } else if let Some(known) = known {
        nodes.extend(previous.into_iter().flatten().filter(|node| {
            !known.iter().any(|entry| {
                entry.name.as_deref() == Some(node.name.as_str()) && entry.kind == node.kind
            })
        }));
    }
    nodes
}

fn ensure_chain<'a>(
    siblings: &'a mut Vec<TreeNode>,
    names: &[String],
    python: bool,
) -> Option<&'a mut TreeNode> {
    let (name, rest) = names.split_first()?;
    let kind = if rest.is_empty() {
        NodeKind::Test
    } else {
        NodeKind::Suite
    };
    let parameter_parent = python && matches!(rest, [case] if parameter_case(case));
    let index = siblings
        .iter()
        .position(|node| {
            node.name == *name
                && (node.kind == kind
                    || (parameter_parent && node.kind == NodeKind::Test)
                    || (python && rest.is_empty() && parameter_group(node)))
        })
        .unwrap_or_else(|| {
            siblings.push(TreeNode::new(kind, name.clone()));
            siblings.len() - 1
        });
    let node = &mut siblings[index];
    if node.kind != kind {
        let line = node.line;
        *node = TreeNode::new(kind, name.clone());
        node.line = line;
    }
    if rest.is_empty() {
        Some(node)
    } else {
        ensure_chain(&mut node.children, rest, python)
    }
}

fn apply_test(children: &mut Vec<TreeNode>, test: &TestReport, merge: bool, python: bool) {
    if let Some(node) = ensure_chain(children, &test.names, python) {
        node.line = node.line.or(test.line);
        if test.projects.is_empty() {
            node.status = test.status;
            node.failures.clone_from(&test.failures);
            if test.duration_ms.is_some() {
                node.duration_ms = test.duration_ms;
            }
            node.projects.clear();
        } else {
            if merge {
                merge_projects(&mut node.projects, &test.projects);
            } else {
                node.projects.clone_from(&test.projects);
            }
            (node.status, node.duration_ms, node.failures) = summarize_projects(&node.projects);
        }
    }
}

fn restore_listing(nodes: &mut [TreeNode], old: &mut [TreeNode]) {
    for node in nodes {
        if let Some(previous) = old
            .iter_mut()
            .find(|previous| previous.kind == node.kind && previous.name == node.name)
        {
            node.line = node.line.or(previous.line);
            node.dynamic = previous.dynamic;
            node.duration_ms = node.duration_ms.or(previous.duration_ms);
            node.output = std::mem::take(&mut previous.output);
            restore_listing(&mut node.children, &mut previous.children);
        }
    }
}

fn clear_running(nodes: &mut [TreeNode]) {
    for node in nodes {
        if node.status == Status::Running {
            node.status = summarize_projects(&node.projects).0;
        }
        clear_running(&mut node.children);
    }
}

fn clear_project_results(nodes: &mut [TreeNode], projects: &[String]) {
    for node in nodes {
        let previous = node.projects.len();
        node.projects
            .retain(|outcome| !projects.contains(&outcome.name));
        if node.projects.len() != previous {
            (node.status, node.duration_ms, node.failures) = summarize_projects(&node.projects);
        }
        clear_project_results(&mut node.children, projects);
    }
}

fn reset_results(nodes: &mut [TreeNode]) {
    for node in nodes {
        node.status = Status::Unknown;
        node.duration_ms = None;
        node.failures.clear();
        node.projects.clear();
        node.output.clear();
        reset_results(&mut node.children);
    }
}

fn collect_failed(
    nodes: &[TreeNode],
    file: &Path,
    names: &mut Vec<String>,
    failed: &mut Vec<(PathBuf, Vec<String>)>,
) {
    for node in nodes {
        names.push(node.name.clone());
        match node.kind {
            NodeKind::Suite => collect_failed(&node.children, file, names, failed),
            NodeKind::Test if node.status == Status::Failed => {
                failed.push((file.to_owned(), names.clone()));
            }
            NodeKind::Test => {}
        }
        names.pop();
    }
}

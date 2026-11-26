use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use tempest_test::{NodeKind, Scope, Status, TestEvent, TestNode, TestTree, TreeNode};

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
    nodes: Vec<TestNode>,
    rows: Vec<GutterTest>,
}

#[derive(Default)]
pub struct TestRuns {
    pub tree: TestTree,
    pub last: Option<LastRun>,
    pub running: bool,
    pub error: Option<String>,
    listings: HashMap<PathBuf, Listing>,
    epoch: u64,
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
        }
        listing.rows.clear();
        gutter_rows(&nodes, &mut Vec::new(), &mut listing.rows);
        listing.rows.sort_by_key(|test| test.row);
        listing.nodes = nodes;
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

    pub fn scope_for(&self, file: &Path, chain: &[String]) -> Scope {
        let file_scope = || Scope::File(file.to_owned());
        let Some(listing) = self.listings.get(file) else {
            return file_scope();
        };
        let mut nodes = listing.nodes.as_slice();
        let mut target = None;
        for name in chain {
            let Some(node) = nodes.iter().find(|node| listed_name(node) == name) else {
                return file_scope();
            };
            if node.dynamic || node.name.is_none() {
                return file_scope();
            }
            target = Some(node);
            nodes = &node.children;
        }
        match target.map(|node| node.kind) {
            Some(NodeKind::Test) => Scope::Test {
                file: file.to_owned(),
                names: chain.to_vec(),
            },
            Some(NodeKind::Suite) => {
                let mut tests = Vec::new();
                if collect_leaves(file, nodes, &mut chain.to_vec(), &mut tests) && !tests.is_empty()
                {
                    Scope::Failed(tests)
                } else {
                    file_scope()
                }
            }
            None => file_scope(),
        }
    }

    pub fn begin(&mut self, run: LastRun) -> u64 {
        self.stop();
        self.epoch += 1;
        self.last = Some(run);
        self.running = true;
        self.error = None;
        self.tree.complete = false;
        self.epoch
    }

    pub fn accepts(&self, epoch: u64) -> bool {
        self.running && epoch == self.epoch
    }

    pub fn apply(&mut self, epoch: u64, event: &TestEvent) -> bool {
        if !self.accepts(epoch) {
            return false;
        }
        self.tree.apply(event);
        if matches!(event, TestEvent::Completed { .. }) {
            self.running = false;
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
            state.scope_for(Path::new(FILE), &chain),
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
            state.scope_for(Path::new(FILE), &names(&["math"])),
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
            state.scope_for(Path::new(FILE), &names(&["math"])),
            Scope::File(FILE.into())
        );
        assert_eq!(
            state.scope_for(Path::new(FILE), &rows[3].chain),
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
}

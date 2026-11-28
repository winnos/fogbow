use crate::{
    measurement::{record, tests::SessionGuard},
    tree::ProjectTree,
};
use gpui::{AppContext, Entity, TestAppContext};
use std::{
    fs,
    path::Path,
    sync::{Arc, atomic::AtomicUsize},
    time::{Duration, Instant},
};
use tempest_project::{ChangeKind, ProjectChange, ProjectEvent};

const NATIVE_TIMEOUT: Duration = Duration::from_secs(30);

fn wait(cx: &mut TestAppContext, ready: impl Fn(&TestAppContext) -> bool) {
    wait_with_timeout(cx, Duration::from_secs(5), ready);
}

fn wait_with_timeout(
    cx: &mut TestAppContext,
    timeout: Duration,
    ready: impl Fn(&TestAppContext) -> bool,
) {
    let deadline = Instant::now() + timeout;
    loop {
        cx.run_until_parked();
        if ready(cx) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "tree did not reach the expected state"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn new_tree(root: &Path, cx: &mut TestAppContext) -> Entity<ProjectTree> {
    cx.update(|app| app.new(|cx| ProjectTree::new(root.to_owned(), cx)))
}

fn watched_tree(root: &Path, cx: &mut TestAppContext) -> (Entity<ProjectTree>, Arc<AtomicUsize>) {
    cx.executor().allow_parking(); // The native watcher wakes the test scheduler from its worker.
    let probe = Arc::new(AtomicUsize::new(0));
    let tree = cx.update(|app| {
        app.new(|cx| {
            let mut tree = ProjectTree::new(root.to_owned(), cx);
            tree.watcher_probe = Some(probe.clone());
            tree
        })
    });
    wait_with_timeout(cx, NATIVE_TIMEOUT, |cx| {
        tree.read_with(cx, |tree, _| tree.watcher_ready)
    });
    (tree, probe)
}

fn deliver(tree: &Entity<ProjectTree>, event: ProjectEvent, cx: &mut TestAppContext) {
    tree.update(cx, |tree, cx| tree.handle_watch_event(Ok(event), cx));
    cx.run_until_parked();
}

fn change(path: &str, kind: ChangeKind) -> ProjectEvent {
    ProjectEvent::Changes(vec![ProjectChange {
        path: path.into(),
        kind,
    }])
}

fn has_path(tree: &Entity<ProjectTree>, path: &Path, cx: &TestAppContext) -> bool {
    tree.read_with(cx, |tree, _| tree.state.key_for_path(path).is_some())
}

fn assert_listings(expected: usize) {
    let counts = record(|m| (m.listings_requested, m.listings.len())).unwrap();
    assert_eq!(counts, (expected, expected));
}

#[gpui::test]
fn ignored_rows_leave_when_the_rules_arrive_without_a_second_listing(cx: &mut TestAppContext) {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    fs::write(root.join(".gitignore"), "dist/\n").unwrap();
    for name in [".git", "node_modules", "dist"] {
        fs::create_dir(root.join(name)).unwrap();
    }
    fs::write(root.join("keep.ts"), "").unwrap();

    let _session = SessionGuard::new();
    let tree = new_tree(root, cx);
    wait(cx, |cx| {
        has_path(&tree, &root.join("keep.ts"), cx)
            && [".git", "node_modules", "dist"]
                .into_iter()
                .all(|name| !has_path(&tree, &root.join(name), cx))
    });
    assert_listings(1);
}

#[gpui::test]
fn a_large_listing_is_pruned_without_a_second_measurement_listing(cx: &mut TestAppContext) {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let large = root.join("large");
    fs::create_dir_all(root.join("node_modules")).unwrap();
    fs::create_dir(&large).unwrap();
    fs::write(root.join(".gitignore"), "*.log\n").unwrap();
    for index in 0..crate::state::tree::PARALLEL_FILTER_THRESHOLD {
        fs::write(large.join(format!("{index:04}.ts")), "").unwrap();
    }
    fs::write(large.join("hidden.log"), "").unwrap();

    let _session = SessionGuard::new();
    let tree = new_tree(root, cx);
    wait(cx, |cx| {
        has_path(&tree, &large, cx) && !has_path(&tree, &root.join("node_modules"), cx)
    });
    tree.update(cx, |tree, cx| {
        tree.expand_path("large", cx);
    });
    wait(cx, |cx| {
        has_path(&tree, &large.join("0000.ts"), cx)
            && !has_path(&tree, &large.join("hidden.log"), cx)
    });
    assert_listings(2);
    let listed = record(|m| m.listings[1].entries).unwrap();
    assert_eq!(listed, crate::state::tree::PARALLEL_FILTER_THRESHOLD + 1);
}

#[gpui::test]
fn the_long_name_scene_selects_the_committed_fixture(cx: &mut TestAppContext) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ts-sample");
    let tree = new_tree(&root, cx);
    tree.update(cx, |tree, cx| {
        tree.arrange(crate::tree::TreeScene::LongName, cx)
    });
    cx.run_until_parked();
    tree.read_with(cx, |tree, _| {
        assert!(tree.scene_ready());
        let key = tree.state.selected().unwrap();
        assert_eq!(
            tree.state.row_for_key(key).unwrap().path,
            root.join("src/util/application-configuration-and-session-diagnostics-reference.md")
        );
    });
}

#[gpui::test]
fn a_file_created_outside_tempest_appears_without_collapsing_the_tree(cx: &mut TestAppContext) {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let src = root.join("src");
    fs::create_dir(&src).unwrap();
    let selected = src.join("z.ts");
    fs::write(&selected, "").unwrap();
    let tree = new_tree(root, cx);
    wait(cx, |cx| has_path(&tree, &src, cx));
    tree.update(cx, |tree, cx| {
        tree.expand_path("src", cx);
    });
    wait(cx, |cx| has_path(&tree, &selected, cx));
    tree.update(cx, |tree, _| {
        let key = tree.state.key_for_path(&selected).unwrap();
        tree.state.select(key.clone());
        tree.context_target = Some(key);
    });

    let added = src.join("a.ts");
    fs::write(&added, "").unwrap();
    assert!(!has_path(&tree, &added, cx));
    deliver(&tree, change("src/a.ts", ChangeKind::Changed), cx);
    wait(cx, |cx| has_path(&tree, &added, cx));
    tree.read_with(cx, |tree, _| {
        let dir = tree.state.key_for_path(&src).unwrap();
        assert!(tree.state.is_expanded(&dir));
        let key = tree.state.key_for_path(&selected).unwrap();
        assert_eq!(tree.state.selected(), Some(key.as_slice()));
        assert_eq!(tree.context_target, Some(key));
    });
}

#[gpui::test]
fn a_file_removed_outside_tempest_disappears(cx: &mut TestAppContext) {
    let fixture = tempfile::tempdir().unwrap();
    let file = fixture.path().join("remove.ts");
    fs::write(&file, "").unwrap();
    let tree = new_tree(fixture.path(), cx);
    wait(cx, |cx| has_path(&tree, &file, cx));
    fs::remove_file(&file).unwrap();
    deliver(&tree, change("remove.ts", ChangeKind::Removed), cx);
    wait(cx, |cx| !has_path(&tree, &file, cx));
}

#[gpui::test]
fn editing_gitignore_hides_the_newly_ignored_row(cx: &mut TestAppContext) {
    let fixture = tempfile::tempdir().unwrap();
    let file = fixture.path().join("debug.log");
    let ignore = fixture.path().join(".gitignore");
    fs::write(&file, "").unwrap();
    fs::write(&ignore, "").unwrap();
    let tree = new_tree(fixture.path(), cx);
    wait(cx, |cx| has_path(&tree, &file, cx));
    fs::write(&ignore, "*.log\n").unwrap();
    deliver(&tree, ProjectEvent::Rescan, cx);
    wait(cx, |cx| !has_path(&tree, &file, cx));
    assert!(file.is_file());
}

#[gpui::test]
fn an_empty_watcher_batch_requests_no_listing(cx: &mut TestAppContext) {
    let fixture = tempfile::tempdir().unwrap();
    let _session = SessionGuard::new();
    let tree = new_tree(fixture.path(), cx);
    wait(cx, |cx| {
        tree.read_with(cx, |tree, _| tree.state.root_loaded())
    });
    deliver(&tree, ProjectEvent::Changes(Vec::new()), cx);
    assert_listings(1);
}

#[gpui::test]
fn a_watcher_relisting_adds_no_measurement_listing(cx: &mut TestAppContext) {
    let fixture = tempfile::tempdir().unwrap();
    let _session = SessionGuard::new();
    let tree = new_tree(fixture.path(), cx);
    wait(cx, |cx| {
        tree.read_with(cx, |tree, _| tree.state.root_loaded())
    });
    assert_listings(1);
    let file = fixture.path().join("added.ts");
    fs::write(&file, "").unwrap();
    deliver(&tree, change("added.ts", ChangeKind::Changed), cx);
    wait(cx, |cx| has_path(&tree, &file, cx));
    assert_listings(1);
}

#[gpui::test]
#[ignore = "waits for real FSEvents delivery, which has no latency bound on a loaded host; run scripts/test-native-watch.sh"]
fn native_watcher_refreshes_the_tree_and_stops_when_it_is_dropped(cx: &mut TestAppContext) {
    let fixture = tempfile::tempdir().unwrap();
    let (tree, probe) = watched_tree(fixture.path(), cx);
    let added = fixture.path().join("native.ts");
    fs::write(&added, "").unwrap();
    wait_with_timeout(cx, NATIVE_TIMEOUT, |cx| has_path(&tree, &added, cx));

    drop(tree);
    cx.update(|_| ());
    // The worker owns the remaining probe until its callback is released.
    wait_with_timeout(cx, NATIVE_TIMEOUT, |_| Arc::strong_count(&probe) == 1);
}

#[gpui::test]
#[ignore = "waits for real FSEvents delivery, which has no latency bound on a loaded host; run scripts/test-native-watch.sh"]
fn dropping_the_tree_stops_its_watcher(cx: &mut TestAppContext) {
    let fixture = tempfile::tempdir().unwrap();
    let (tree, probe) = watched_tree(fixture.path(), cx);
    drop(tree);
    cx.update(|_| ());
    wait_with_timeout(cx, NATIVE_TIMEOUT, |_| Arc::strong_count(&probe) == 1);
}

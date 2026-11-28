use super::support::Sandbox;
use serde_json::{Value, json};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    sync::{Arc, Barrier},
    thread,
    time::{Duration, UNIX_EPOCH},
};
use tempest_history::{Capture, EventKind, ProjectHistory, Retention};
use tempest_project::path_key;

fn open(sandbox: &Sandbox) -> ProjectHistory {
    ProjectHistory::open(&sandbox.app_support, &sandbox.project, Retention::default()).unwrap()
}

fn log(sandbox: &Sandbox) -> PathBuf {
    let key = path_key(&sandbox.project.canonicalize().unwrap());
    sandbox
        .app_support
        .join("local-history/v1/projects")
        .join(key)
        .join("events.jsonl")
}

fn content<'a>(path: &'a str, bytes: &'a [u8]) -> Capture<'a> {
    Capture::Content {
        path: Path::new(path),
        bytes,
    }
}

fn save(history: &ProjectHistory, name: &str, bytes: &[u8]) {
    history
        .record(EventKind::Save, None, &[content(name, bytes)])
        .unwrap()
        .unwrap();
}

#[test]
fn a_group_writes_one_line_per_file_and_shares_the_object() {
    let sandbox = Sandbox::new();
    let history = open(&sandbox);
    let group = history
        .record(
            EventKind::Refactor,
            Some("Rename symbol"),
            &[content("a.ts", b"same"), content("b.ts", b"same")],
        )
        .unwrap()
        .unwrap();
    let events = history.events().unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].path.as_deref(), Some(Path::new("a.ts")));
    assert_eq!(events[1].path.as_deref(), Some(Path::new("b.ts")));
    assert_ne!(events[0].id, events[1].id);
    assert_ne!(events[0].index, events[1].index);
    assert_eq!(events[0].object, events[1].object);
    assert!(
        events
            .iter()
            .all(|e| e.group == group && e.label.as_deref() == Some("Rename symbol"))
    );
    assert_eq!(sandbox.objects().len(), 1);
    let raw = fs::read_to_string(log(&sandbox)).unwrap();
    assert_eq!(raw.lines().count(), 2);
    let line: Value = serde_json::from_str(raw.lines().next().unwrap()).unwrap();
    assert_eq!(line["kind"], "refactor");
    assert_eq!(line["len"], 4);
    assert_eq!(line["path"], "a.ts");
}

#[test]
fn duplicate_saves_and_baselines_append_nothing() {
    let sandbox = Sandbox::new();
    let history = open(&sandbox);
    let baseline = Capture::Baseline {
        path: Path::new("a.ts"),
        bytes: b"before",
    };
    history
        .record(EventKind::Save, None, &[baseline])
        .unwrap()
        .unwrap();
    assert_eq!(
        history.record(EventKind::Save, None, &[baseline]).unwrap(),
        None
    );
    assert_eq!(
        history
            .record(EventKind::Save, None, &[content("a.ts", b"before")])
            .unwrap(),
        None
    );
    let events = history.events().unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, EventKind::Baseline);
}

#[test]
fn operation_events_keep_their_line_when_the_revision_already_exists() {
    let sandbox = Sandbox::new();
    let history = open(&sandbox);
    save(&history, "a.ts", b"same");
    for kind in [
        EventKind::Vcs,
        EventKind::Refactor,
        EventKind::External,
        EventKind::Revert,
    ] {
        let group = history
            .record(kind, Some("Operation"), &[content("a.ts", b"same")])
            .unwrap()
            .expect("operation should append despite identical content");
        let events = history.events().unwrap();
        let event = events.last().unwrap();
        assert_eq!(event.kind, kind);
        assert_eq!(event.group, group);
        assert_eq!(event.id, events[0].id);
        assert_eq!(event.index, events[0].index);
        assert_eq!(event.object, events[0].object);
    }
    assert_eq!(history.events().unwrap().len(), 5);
    assert_eq!(
        sandbox
            .open(Retention::default())
            .revisions(&sandbox.project.join("a.ts"))
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn the_size_limit_accepts_eight_mebibytes_and_skips_larger_content() {
    let sandbox = Sandbox::new();
    let history = open(&sandbox);
    let over = vec![b'x'; 8 * 1024 * 1024 + 1];
    assert!(ProjectHistory::storable_len((over.len() - 1) as u64));
    assert!(!ProjectHistory::storable_len(over.len() as u64));
    assert!(ProjectHistory::storable(&over[1..]));
    assert_eq!(
        history
            .record(EventKind::Save, None, &[content("a.ts", &over)])
            .unwrap(),
        None
    );
    assert!(sandbox.indexes().is_empty());
    assert!(history.events().unwrap().is_empty());
}

#[test]
fn project_history_skips_nul_and_invalid_utf8_but_the_core_can_store_them() {
    let sandbox = Sandbox::new();
    let history = open(&sandbox);
    let core = sandbox.open(Retention::default());
    let path = sandbox.project.join("a.ts");
    for bytes in [&b"text\0"[..], b"\xff"] {
        assert_eq!(
            history
                .record(EventKind::External, None, &[content("a.ts", bytes)])
                .unwrap(),
            None
        );
        let revision = core.record(&path, bytes).unwrap().unwrap();
        assert_eq!(core.content(&path, revision.id).unwrap(), bytes);
    }
    assert!(history.events().unwrap().is_empty());
}

#[test]
fn a_label_event_has_no_revision_or_path() {
    let sandbox = Sandbox::new();
    let history = open(&sandbox);
    let group = history
        .record(EventKind::Label, Some("Before moving files"), &[])
        .unwrap()
        .unwrap();
    let events = history.events().unwrap();
    let [event] = events.as_slice() else {
        panic!("expected one label")
    };
    assert_eq!(event.kind, EventKind::Label);
    assert_eq!(event.group, group);
    assert_eq!(event.label.as_deref(), Some("Before moving files"));
    assert_eq!(event.id, 0);
    assert!(event.path.is_none() && event.index.is_none() && event.object.is_none());
}

#[test]
fn tags_point_to_the_newest_revision_in_the_per_file_store() {
    let sandbox = Sandbox::new();
    let history = open(&sandbox);
    let core = sandbox.open(Retention::default());
    let path = Path::new("a.ts");
    assert!(
        !history
            .tag_newest(EventKind::Vcs, "Rollback", path)
            .unwrap()
    );
    save(&history, "a.ts", b"older");
    let newest = core
        .record(&sandbox.project.join(path), b"newest")
        .unwrap()
        .unwrap();
    assert!(
        history
            .tag_newest(EventKind::Vcs, "Rollback", path)
            .unwrap()
    );
    let events = history.events().unwrap();
    let event = events.last().unwrap();
    assert_eq!(event.id, newest.id);
    assert_eq!(event.kind, EventKind::Vcs);
    assert_eq!(event.path.as_deref(), Some(path));
    assert_eq!(event.label.as_deref(), Some("Rollback"));
}

#[test]
fn deletion_points_to_the_newest_revision_and_skips_an_unknown_file() {
    let sandbox = Sandbox::new();
    let history = open(&sandbox);
    let deletion = Capture::Deleted {
        path: Path::new("a.ts"),
    };
    assert_eq!(
        history
            .record(EventKind::Delete, None, &[deletion])
            .unwrap(),
        None
    );
    save(&history, "a.ts", b"first");
    save(&history, "a.ts", b"last");
    history
        .record(EventKind::Delete, None, &[deletion])
        .unwrap()
        .unwrap();
    let events = history.events().unwrap();
    assert_eq!(events.len(), 3);
    assert_eq!(events[2].kind, EventKind::Delete);
    assert_eq!(events[2].id, events[1].id);
    assert_eq!(events[2].object, events[1].object);
}

#[test]
fn projects_have_separate_logs_but_share_objects() {
    let sandbox = Sandbox::new();
    let history = open(&sandbox);
    let second_root = sandbox.project.with_file_name("another-project");
    fs::create_dir(&second_root).unwrap();
    let second =
        ProjectHistory::open(&sandbox.app_support, &second_root, Retention::default()).unwrap();
    save(&history, "a.ts", b"shared");
    save(&second, "b.ts", b"shared");
    assert_eq!(
        history.events().unwrap()[0].path.as_deref(),
        Some(Path::new("a.ts"))
    );
    assert_eq!(
        second.events().unwrap()[0].path.as_deref(),
        Some(Path::new("b.ts"))
    );
    assert_eq!(sandbox.objects().len(), 1);
}

#[test]
fn a_symlinked_root_opens_the_same_project_log() {
    let sandbox = Sandbox::new();
    let history = open(&sandbox);
    let alias = sandbox.project.with_file_name("project-alias");
    symlink(&sandbox.project, &alias).unwrap();
    let through_alias =
        ProjectHistory::open(&sandbox.app_support, &alias, Retention::default()).unwrap();
    assert_eq!(history.root(), through_alias.root());
    save(&history, "a.ts", b"one");
    save(&through_alias, "a.ts", b"two");
    assert_eq!(history.events().unwrap(), through_alias.events().unwrap());
    assert_eq!(history.events().unwrap().len(), 2);
}

#[test]
fn a_torn_last_line_does_not_hide_the_next_append() {
    let sandbox = Sandbox::new();
    let history = open(&sandbox);
    save(&history, "a.ts", b"first");
    OpenOptions::new()
        .append(true)
        .open(log(&sandbox))
        .unwrap()
        .write_all(b"{\"id\":")
        .unwrap();
    assert_eq!(history.events().unwrap().len(), 1);
    let reopened = open(&sandbox);
    save(&reopened, "a.ts", b"second");
    let events = history.events().unwrap();
    assert_eq!(events.len(), 2);
    assert!(events[1].id > events[0].id);
    assert_ne!(events[0].object, events[1].object);
}

#[test]
fn malformed_paths_and_storage_keys_are_ignored() {
    let sandbox = Sandbox::new();
    let history = open(&sandbox);
    save(&history, "a.ts", b"first");
    let log = log(&sandbox);
    let good: Value = serde_json::from_slice(&fs::read(&log).unwrap()).unwrap();
    let mut file = OpenOptions::new().append(true).open(log).unwrap();
    for (field, value) in [
        ("object", "a"),
        ("object", &"g".repeat(64)),
        ("index", "../../outside"),
        ("path", "/outside.ts"),
        ("path", "src/../../outside.ts"),
        ("from", "/outside.ts"),
    ] {
        let mut bad = good.clone();
        bad[field] = json!(value);
        writeln!(file, "{bad}").unwrap();
    }
    assert_eq!(history.events().unwrap().len(), 1);
}

#[test]
fn event_readers_skip_references_to_a_revision_pruned_by_an_old_handle() {
    let sandbox = Sandbox::new();
    let history = open(&sandbox);
    save(&history, "a.ts", b"first");
    save(&history, "a.ts", b"second");
    let expected = history.events().unwrap().pop().unwrap();
    let core = sandbox.open(Retention {
        max_age_days: 0,
        max_total_bytes: 6,
    });
    core.prune().unwrap();
    assert_eq!(
        fs::read_to_string(log(&sandbox)).unwrap().lines().count(),
        2
    );
    assert_eq!(history.events().unwrap(), [expected]);
}

#[test]
fn concurrent_handles_do_not_lose_lines_or_reuse_ids() {
    let sandbox = Sandbox::new();
    let first = open(&sandbox);
    let second = open(&sandbox);
    let third = open(&sandbox);
    let barrier = Arc::new(Barrier::new(2));
    thread::scope(|scope| {
        for (history, name) in [(first, "a.ts"), (second, "b.ts")] {
            let barrier = Arc::clone(&barrier);
            scope.spawn(move || {
                for n in 0..8 {
                    barrier.wait();
                    save(&history, name, n.to_string().as_bytes());
                }
            });
        }
    });
    let events = third.events().unwrap();
    assert_eq!(events.len(), 16);
    assert!(
        events
            .windows(2)
            .all(|pair| pair[0].id < pair[1].id && pair[0].group < pair[1].group)
    );
}

#[test]
fn the_injected_clock_stamps_event_time() {
    let sandbox = Sandbox::new();
    let history = ProjectHistory::open_with_clock(
        &sandbox.app_support,
        &sandbox.project,
        Retention::default(),
        || UNIX_EPOCH + Duration::from_millis(12_345),
    )
    .unwrap();
    save(&history, "a.ts", b"clock");
    assert_eq!(history.events().unwrap()[0].at_ms, 12_345);
}

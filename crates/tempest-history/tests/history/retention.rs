use crate::support::Sandbox;
use std::{
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tempest_history::{Capture, EventKind, HistoryError, ProjectHistory, Retention};
use tempest_project::path_key;

#[test]
fn evicts_the_oldest_revisions_across_files_to_meet_the_size_cap() {
    let sandbox = Sandbox::new();
    let store = sandbox.open(Retention {
        max_age_days: 0,
        max_total_bytes: 1024 * 1024,
    });
    let a = sandbox.project.join("a.txt");
    let b = sandbox.project.join("b.txt");
    let revisions: Vec<_> = [&a, &b, &a, &b, &a, &b]
        .into_iter()
        .enumerate()
        .map(|(i, path)| {
            store
                .record(path, &vec![i as u8; 256 * 1024])
                .unwrap()
                .unwrap()
        })
        .collect();

    store.prune().unwrap();

    assert_eq!(store.revisions(&a).unwrap(), [revisions[4], revisions[2]]);
    assert_eq!(store.revisions(&b).unwrap(), [revisions[5], revisions[3]]);
    assert_eq!(sandbox.objects().len(), 4);
}

#[test]
fn counts_shared_objects_once_and_evicts_even_the_newest_to_meet_the_cap() {
    let sandbox = Sandbox::new();
    let keep = Retention {
        max_age_days: 0,
        max_total_bytes: 8,
    };
    let store = sandbox.open(keep);
    let a = sandbox.project.join("a.txt");
    let b = sandbox.project.join("b.txt");
    let shared = store.record(&a, b"same").unwrap().unwrap();
    let newest_a = store.record(&a, b"next").unwrap().unwrap();
    let newest_b = store.record(&b, b"same").unwrap().unwrap();

    store.prune().unwrap();
    assert_eq!(store.revisions(&a).unwrap(), [newest_a, shared]);

    let smaller = sandbox.open(Retention {
        max_total_bytes: 1,
        ..keep
    });
    assert!(smaller.revisions(&a).unwrap().is_empty());
    assert!(smaller.revisions(&b).unwrap().is_empty());
    assert!(matches!(
        smaller.content(&a, newest_a.id),
        Err(HistoryError::NoSuchRevision)
    ));
    assert!(matches!(
        smaller.content(&b, newest_b.id),
        Err(HistoryError::NoSuchRevision)
    ));
    assert!(sandbox.objects().is_empty());
}

#[test]
fn protects_objects_when_an_active_or_quarantined_index_is_unreadable() {
    let sandbox = Sandbox::new();
    let store = sandbox.open(Retention::default());
    let path = sandbox.project.join("file.txt");
    store.record(&path, b"original").unwrap().unwrap();
    let index = sandbox.indexes().pop().unwrap();
    let old_blob = sandbox.objects().pop().unwrap();
    fs::write(&index, []).unwrap();
    let result = store.prune();
    assert_eq!(
        fs::read(&old_blob).expect("active unreadable index must protect its blob"),
        b"original"
    );
    assert!(matches!(result, Err(HistoryError::Corrupt(_))));
    drop(store);

    let store = sandbox.open(Retention::default());
    store.record(&path, b"replacement").unwrap().unwrap();
    let result = store.prune();
    assert_eq!(
        fs::read(&old_blob).expect("quarantined unreadable index must protect its blob"),
        b"original"
    );
    assert!(matches!(result, Err(HistoryError::Corrupt(_))));
    assert_eq!(sandbox.objects().len(), 2);
}

#[test]
fn sweeps_an_object_orphaned_by_an_unpublished_index() {
    let sandbox = Sandbox::new();
    let store = sandbox.open(Retention {
        max_age_days: 0,
        max_total_bytes: 0,
    });
    let path = sandbox.project.join("file.txt");
    store.record(&path, b"orphan").unwrap().unwrap();
    fs::remove_file(sandbox.indexes().pop().unwrap()).unwrap();
    let blob = sandbox.objects().pop().unwrap();

    store.prune().unwrap();

    assert!(!blob.exists());
}

fn project_history(
    sandbox: &Sandbox,
    retention: Retention,
    clock: fn() -> SystemTime,
) -> ProjectHistory {
    ProjectHistory::open_with_clock(&sandbox.app_support, &sandbox.project, retention, clock)
        .unwrap()
}

fn project_log(sandbox: &Sandbox) -> PathBuf {
    let key = path_key(&sandbox.project.canonicalize().unwrap());
    sandbox
        .app_support
        .join("local-history/v1/projects")
        .join(key)
        .join("events.jsonl")
}

fn save(history: &ProjectHistory, path: &str, bytes: &[u8]) {
    history
        .record(
            EventKind::Save,
            None,
            &[Capture::Content {
                path: Path::new(path),
                bytes,
            }],
        )
        .unwrap()
        .unwrap();
}

fn day<const DAYS: u64>() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(DAYS * 86_400)
}

#[test]
fn age_prune_drops_expired_revision_lines_and_preserves_event_order() {
    let sandbox = Sandbox::new();
    let history = project_history(&sandbox, Retention::default(), day::<1>);
    save(&history, "a.ts", b"older");
    let history = project_history(
        &sandbox,
        Retention {
            max_age_days: 0,
            ..Retention::default()
        },
        day::<10>,
    );
    save(&history, "a.ts", b"newer");
    save(&history, "z.ts", b"other");
    let raw = fs::read_to_string(project_log(&sandbox)).unwrap();
    let (_, retained) = raw.split_once('\n').unwrap();

    let history = project_history(&sandbox, Retention::default(), day::<10>);

    assert_eq!(fs::read_to_string(project_log(&sandbox)).unwrap(), retained);
    assert_eq!(history.revisions(Path::new("a.ts")).unwrap().len(), 1);
}

#[test]
fn age_prune_drops_old_labels() {
    let sandbox = Sandbox::new();
    let history = project_history(&sandbox, Retention::default(), day::<1>);
    history.record(EventKind::Label, Some("old"), &[]).unwrap();
    let history = project_history(&sandbox, Retention::default(), day::<10>);
    history.record(EventKind::Label, Some("new"), &[]).unwrap();

    let events = history.events().unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].label.as_deref(), Some("new"));
}

#[test]
fn age_prune_drops_old_groups_and_their_shared_revision() {
    let sandbox = Sandbox::new();
    let path = Path::new("a.ts");
    let history = project_history(&sandbox, Retention::default(), day::<1>);
    save(&history, "a.ts", b"unchanged");
    for _ in 0..10 {
        history
            .record(
                EventKind::Vcs,
                Some("Before Checkout"),
                &[Capture::Content {
                    path,
                    bytes: b"unchanged",
                }],
            )
            .unwrap()
            .unwrap();
    }
    assert_eq!(history.events().unwrap().len(), 11);
    let history = project_history(&sandbox, Retention::default(), day::<10>);

    assert!(fs::read(project_log(&sandbox)).unwrap().is_empty());
    assert!(history.revisions(path).unwrap().is_empty());
}

#[test]
fn size_prune_removes_lines_that_point_to_evicted_revisions() {
    let sandbox = Sandbox::new();
    let history = project_history(&sandbox, Retention::default(), day::<1>);
    save(&history, "a.ts", &[b'a'; 1024]);
    save(&history, "a.ts", &[b'b'; 512]);
    let raw = fs::read_to_string(project_log(&sandbox)).unwrap();
    let (_, retained) = raw.split_once('\n').unwrap();

    let history = project_history(
        &sandbox,
        Retention {
            max_total_bytes: 1024,
            ..Retention::default()
        },
        day::<1>,
    );

    assert_eq!(fs::read_to_string(project_log(&sandbox)).unwrap(), retained);
    assert_eq!(history.revisions(Path::new("a.ts")).unwrap().len(), 1);
}

#[test]
fn log_bytes_count_toward_the_store_wide_size_cap() {
    let sandbox = Sandbox::new();
    let other = Sandbox::new();
    let history = project_history(&sandbox, Retention::default(), day::<1>);
    save(&history, "a.ts", &[b'a'; 128]);
    history
        .record(EventKind::Label, Some("older"), &[])
        .unwrap();
    let other_history = ProjectHistory::open_with_clock(
        &sandbox.app_support,
        &other.project,
        Retention::default(),
        day::<1>,
    )
    .unwrap();
    other_history
        .record(EventKind::Label, Some("newest"), &[])
        .unwrap();
    let key = path_key(other_history.root());
    let other_log = project_log(&sandbox)
        .parent()
        .unwrap()
        .with_file_name(key)
        .join("events.jsonl");
    let newest_len = fs::metadata(other_log).unwrap().len();

    let history = project_history(
        &sandbox,
        Retention {
            max_total_bytes: 128 + newest_len,
            ..Retention::default()
        },
        day::<1>,
    );

    assert!(history.events().unwrap().is_empty());
    assert_eq!(
        other_history.events().unwrap()[0].label.as_deref(),
        Some("newest")
    );
    assert_eq!(sandbox.objects().len(), 1);
}

#[test]
fn prune_does_not_replace_an_unchanged_log() {
    let sandbox = Sandbox::new();
    let history = project_history(&sandbox, Retention::default(), day::<1>);
    save(&history, "a.ts", b"text");
    let log = project_log(&sandbox);
    let inode = fs::metadata(&log).unwrap().ino();

    let _reopened = project_history(&sandbox, Retention::default(), day::<1>);

    assert_eq!(fs::metadata(log).unwrap().ino(), inode);
}

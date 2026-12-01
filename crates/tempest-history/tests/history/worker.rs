use crate::support::Sandbox;
use std::{
    fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    thread,
    time::Duration,
};
use tempest_history::{
    Capture, EventKind, Expected, ExternalChange, ProjectHistory, Retention, Worker,
};

const LIMIT: Duration = Duration::from_secs(5);

fn history(sandbox: &Sandbox) -> ProjectHistory {
    ProjectHistory::open(&sandbox.app_support, &sandbox.project, Retention::default()).unwrap()
}

fn change(path: &str) -> ExternalChange {
    ExternalChange {
        path: PathBuf::from(path),
        removed: false,
        before: None,
    }
}

fn removed(path: &str) -> ExternalChange {
    ExternalChange {
        removed: true,
        ..change(path)
    }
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

#[test]
fn jobs_run_in_order_on_the_named_history_thread() {
    let sandbox = Sandbox::new();
    let worker = Worker::spawn(Arc::new(history(&sandbox)));
    let (tx, rx) = mpsc::channel();
    for i in 0..4 {
        let tx = tx.clone();
        worker.run(move |_, _| {
            assert_eq!(thread::current().name(), Some("tempest-history"));
            tx.send(i).unwrap();
        });
    }
    drop(tx);

    assert!(worker.drain(LIMIT));
    assert_eq!(rx.into_iter().collect::<Vec<_>>(), [0, 1, 2, 3]);
}

#[test]
fn drain_returns_true_after_all_jobs_finish() {
    let sandbox = Sandbox::new();
    let worker = Worker::spawn(Arc::new(history(&sandbox)));
    worker.run(|history, _| save(history, "queued.ts", b"queued"));

    assert!(worker.drain(LIMIT));
    assert_eq!(history(&sandbox).events().unwrap().len(), 1);
}

#[test]
fn drain_times_out_when_a_job_cannot_finish() {
    let sandbox = Sandbox::new();
    let worker = Worker::spawn(Arc::new(history(&sandbox)));
    let (started, running) = mpsc::channel();
    let (release, blocked) = mpsc::channel();
    let (finished, done) = mpsc::channel();
    worker.run(move |_, _| {
        started.send(()).unwrap();
        blocked.recv().unwrap();
        finished.send(()).unwrap();
    });
    running.recv_timeout(LIMIT).unwrap();

    assert!(!worker.drain(Duration::ZERO));
    release.send(()).unwrap();
    done.recv_timeout(LIMIT).unwrap();
}

#[test]
fn dropping_the_worker_returns_while_its_queued_jobs_still_finish() {
    let sandbox = Sandbox::new();
    let worker = Worker::spawn(Arc::new(history(&sandbox)));
    let (release, blocked) = mpsc::channel();
    let (finished, done) = mpsc::channel();
    worker.run(move |_, _| blocked.recv().unwrap());
    worker.run(move |history, _| {
        save(history, "queued.ts", b"queued");
        finished.send(()).unwrap();
    });
    let (dropped, observe_drop) = mpsc::channel();
    let drop_thread = thread::spawn(move || {
        drop(worker);
        dropped.send(()).unwrap();
    });

    let returned_before_release = observe_drop.recv_timeout(LIMIT);
    release.send(()).unwrap();
    drop_thread.join().unwrap();
    returned_before_release.unwrap();
    done.recv_timeout(LIMIT).unwrap();
    assert_eq!(history(&sandbox).events().unwrap().len(), 1);
}

#[test]
fn saves_take_priority_over_queued_external_jobs_and_keep_fifo_order() {
    let sandbox = Sandbox::new();
    let worker = Worker::spawn(Arc::new(history(&sandbox)));
    let (started, running) = mpsc::channel();
    let (release, blocked) = mpsc::channel();
    worker.run_external(move |_, _| {
        started.send(()).unwrap();
        blocked.recv().unwrap();
    });
    running.recv_timeout(LIMIT).unwrap();
    let (tx, rx) = mpsc::channel();
    for (external, name) in [
        (true, "external 1"),
        (false, "save 1"),
        (true, "external 2"),
        (false, "save 2"),
    ] {
        let tx = tx.clone();
        let job = move |_: &ProjectHistory, _: &mut Expected| tx.send(name).unwrap();
        if external {
            worker.run_external(job);
        } else {
            worker.run(job);
        }
    }
    drop(tx);
    release.send(()).unwrap();

    assert!(worker.drain(LIMIT));
    assert_eq!(
        rx.into_iter().collect::<Vec<_>>(),
        ["save 1", "save 2", "external 1", "external 2"]
    );
}

#[test]
fn changed_content_is_recorded_as_external() {
    let sandbox = Sandbox::new();
    let history = history(&sandbox);
    save(&history, "a.ts", b"before");
    fs::write(sandbox.project.join("a.ts"), b"external").unwrap();

    let group = history
        .record_watcher_changes(&[change("a.ts")], &mut Expected::default())
        .unwrap()
        .unwrap();

    let event = history.events().unwrap().pop().unwrap();
    assert_eq!(event.kind, EventKind::External);
    assert_eq!(event.group, group);
    assert_eq!(
        history
            .content(event.object.as_deref().unwrap(), event.len)
            .unwrap(),
        b"external"
    );
}

#[test]
fn content_equal_to_the_newest_revision_does_not_create_an_event() {
    let sandbox = Sandbox::new();
    let history = history(&sandbox);
    save(&history, "a.ts", b"already stored");
    fs::write(sandbox.project.join("a.ts"), b"already stored").unwrap();

    assert_eq!(
        history
            .record_watcher_changes(&[change("a.ts")], &mut Expected::default())
            .unwrap(),
        None
    );
    assert_eq!(history.events().unwrap().len(), 1);
}

#[test]
fn expected_write_is_suppressed_and_the_next_identical_change_is_recorded() {
    let sandbox = Sandbox::new();
    let history = history(&sandbox);
    let mut expected = Expected::default();
    save(&history, "a.ts", b"older");
    expected.expect(Path::new("a.ts"), b"expected");
    fs::write(sandbox.project.join("a.ts"), b"expected").unwrap();

    assert_eq!(
        history
            .record_watcher_changes(&[change("a.ts")], &mut expected)
            .unwrap(),
        None
    );
    assert_eq!(history.events().unwrap().len(), 1);
    assert!(
        history
            .record_watcher_changes(&[change("a.ts")], &mut expected)
            .unwrap()
            .is_some()
    );
    assert_eq!(
        history.events().unwrap().last().unwrap().kind,
        EventKind::External
    );
}

#[test]
fn expected_write_is_consumed_even_when_the_content_was_already_saved() {
    let sandbox = Sandbox::new();
    let history = history(&sandbox);
    let mut expected = Expected::default();
    expected.expect(Path::new("a.ts"), b"expected");
    save(&history, "a.ts", b"expected");
    let file = sandbox.project.join("a.ts");
    fs::write(&file, b"expected").unwrap();
    assert_eq!(
        history
            .record_watcher_changes(&[change("a.ts")], &mut expected)
            .unwrap(),
        None
    );
    save(&history, "a.ts", b"intervening save");

    assert!(
        history
            .record_watcher_changes(&[change("a.ts")], &mut expected)
            .unwrap()
            .is_some()
    );
}

#[test]
fn first_change_with_a_before_image_records_baseline_then_external() {
    let sandbox = Sandbox::new();
    let history = history(&sandbox);
    fs::write(sandbox.project.join("a.ts"), b"after").unwrap();
    let mut change = change("a.ts");
    change.before = Some(b"before".to_vec());

    let group = history
        .record_watcher_changes(&[change], &mut Expected::default())
        .unwrap()
        .unwrap();

    let events = history.events().unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(
        [events[0].kind, events[1].kind],
        [EventKind::Baseline, EventKind::External]
    );
    assert!(events.iter().all(|event| event.group == group));
    assert_eq!(
        history
            .content(events[0].object.as_deref().unwrap(), events[0].len)
            .unwrap(),
        b"before"
    );
}

#[test]
fn removed_file_gets_a_delete_line_pointing_to_its_revision() {
    let sandbox = Sandbox::new();
    let history = history(&sandbox);
    save(&history, "a.ts", b"old content");
    let id = history.events().unwrap()[0].id;

    history
        .record_watcher_changes(&[removed("a.ts")], &mut Expected::default())
        .unwrap()
        .unwrap();

    let event = history.events().unwrap().pop().unwrap();
    assert_eq!(event.kind, EventKind::Delete);
    assert_eq!(event.id, id);
}

#[test]
fn one_removed_directory_records_each_known_descendant_in_one_group() {
    let sandbox = Sandbox::new();
    let history = history(&sandbox);
    let folder = sandbox.project.join("src");
    fs::create_dir_all(folder.join("nested")).unwrap();
    save(&history, "src/a.ts", b"first");
    save(&history, "src/nested/b.ts", b"second");
    save(&history, "src-other.ts", b"unrelated");
    fs::remove_dir_all(folder).unwrap();

    let group = history
        .record_watcher_changes(&[removed("src")], &mut Expected::default())
        .unwrap()
        .unwrap();

    let events: Vec<_> = history
        .events()
        .unwrap()
        .into_iter()
        .filter(|event| event.group == group)
        .collect();
    assert_eq!(events.len(), 2);
    assert!(
        events
            .iter()
            .all(|event| event.kind == EventKind::Delete && event.id != 0)
    );
    assert_eq!(events[0].path.as_deref(), Some(Path::new("src/a.ts")));
    assert_eq!(
        events[1].path.as_deref(),
        Some(Path::new("src/nested/b.ts"))
    );
}

#[test]
fn oversized_sparse_file_is_skipped() {
    let sandbox = Sandbox::new();
    let history = history(&sandbox);
    fs::File::create(sandbox.project.join("large.ts"))
        .unwrap()
        .set_len(8 * 1024 * 1024 + 1)
        .unwrap();

    assert_eq!(
        history
            .record_watcher_changes(&[change("large.ts")], &mut Expected::default())
            .unwrap(),
        None
    );
    assert!(history.events().unwrap().is_empty());
    assert!(sandbox.objects().is_empty());
}

#[test]
fn a_whole_batch_shares_one_group() {
    let sandbox = Sandbox::new();
    let history = history(&sandbox);
    save(&history, "removed.ts", b"old content");
    fs::write(sandbox.project.join("a.ts"), b"first").unwrap();
    fs::write(sandbox.project.join("b.ts"), b"second").unwrap();

    let group = history
        .record_watcher_changes(
            &[change("a.ts"), removed("removed.ts"), change("b.ts")],
            &mut Expected::default(),
        )
        .unwrap()
        .unwrap();

    let events = history.events().unwrap();
    assert_eq!(events.len(), 4);
    assert!(events[1..].iter().all(|event| event.group == group));
}

#[test]
fn expectations_evict_the_oldest_after_256_distinct_paths() {
    let sandbox = Sandbox::new();
    let history = history(&sandbox);
    let mut expected = Expected::default();
    let mut changes = Vec::new();
    for index in 0..257 {
        let name = format!("{index}.ts");
        expected.expect(Path::new(&name), b"expected");
        fs::write(sandbox.project.join(&name), b"expected").unwrap();
        changes.push(change(&name));
    }

    history
        .record_watcher_changes(&changes, &mut expected)
        .unwrap()
        .unwrap();

    let events = history.events().unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].path.as_deref(), Some(Path::new("0.ts")));
}

#[test]
fn external_capture_skips_symlinks_and_escaping_parents_under_a_symlinked_root() {
    let sandbox = Sandbox::new();
    let symlink_root = tempfile::tempdir_in("/tmp").unwrap();
    let alias = symlink_root.path().join("alias");
    symlink(&sandbox.project, &alias).unwrap();
    let outside = sandbox.project.with_file_name("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("secret.ts"), b"outside").unwrap();
    fs::write(sandbox.project.join("local.ts"), b"inside").unwrap();
    symlink(outside.join("secret.ts"), sandbox.project.join("leaf.ts")).unwrap();
    symlink(&outside, sandbox.project.join("parent")).unwrap();
    let history = ProjectHistory::open(&sandbox.app_support, &alias, Retention::default()).unwrap();

    history
        .record_watcher_changes(
            &[
                change("leaf.ts"),
                change("parent/secret.ts"),
                change("local.ts"),
            ],
            &mut Expected::default(),
        )
        .unwrap()
        .unwrap();

    let events = history.events().unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].path.as_deref(), Some(Path::new("local.ts")));
}

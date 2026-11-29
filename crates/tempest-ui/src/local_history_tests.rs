use crate::{
    foundation::Foundation,
    git_test_support::Fixture,
    local_history::Recorder,
    refactor::{HistoryMark, Origin},
    refactor_test_support::{Workbench, edit_file, uri},
    state::{
        settings::{self, Settings},
        theme::Appearance,
    },
    theme_adapter::ThemeAdapter,
};
use gpui::{Entity, TestAppContext};
use serde_json::json;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    time::{Duration, SystemTime},
};
use tempest_history::{Capture, Event, EventKind, ExternalChange, ProjectHistory, Retention};
use tempest_project::{ChangeKind, ProjectChange, ProjectEvent};
use tempest_text::{Change, EditKind, SelectionSet, Transaction};

const FILE: &str = "notes.txt";

fn open_shell(cx: &mut TestAppContext) -> Entity<Foundation> {
    cx.update(|app| {
        gpui_component::init(app);
        app.set_global(ThemeAdapter::new(Appearance::Dark));
    });
    cx.add_window(Foundation::new).root(cx).unwrap()
}

fn attach(owner: &Entity<Foundation>, cx: &mut TestAppContext, root: &Path, support: &Path) {
    owner.update(cx, |view, cx| {
        view.open_project(root.to_owned(), cx);
        view.begin_folder_trust(support.to_owned(), cx);
    });
    cx.run_until_parked();
}

fn recorder(owner: &Entity<Foundation>, cx: &TestAppContext) -> Recorder {
    owner.read_with(cx, |view, _| {
        view.history_recorder().expect("project recorder")
    })
}

fn fixture(cx: &mut TestAppContext) -> (tempfile::TempDir, Workbench) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    fs::create_dir(&root).unwrap();
    let mut work = Workbench::new(&root, cx);
    work.update(|view, _, cx| view.begin_folder_trust(temp.path().join("support"), cx));
    work.settle();
    (temp, work)
}

fn history(work: &Workbench) -> Recorder {
    work.read(|view, _| view.history_recorder().expect("project recorder"))
}

fn flush(recorder: &Recorder) {
    recorder.flush_for_test();
}

fn snapshots(recorder: &Recorder) -> Vec<(EventKind, Vec<u8>)> {
    flush(recorder);
    let history = recorder.history();
    history
        .events()
        .unwrap()
        .into_iter()
        .map(|event| {
            assert_eq!(event.path.as_deref(), Some(Path::new(FILE)));
            (
                event.kind,
                history
                    .content(event.object.as_deref().unwrap(), event.len)
                    .unwrap(),
            )
        })
        .collect()
}

fn edit(work: &mut Workbench, text: &str) {
    work.update(|view, _, _| {
        let doc = view.documents.active.unwrap();
        let doc = view.documents.get_mut(doc).unwrap();
        let len = doc.buffer.as_ref().unwrap().len_bytes();
        doc.apply(
            &Transaction::new(
                vec![Change::new(0..len, text)],
                SelectionSet::caret(0),
                SelectionSet::caret(0),
            ),
            EditKind::Isolated,
            Duration::ZERO,
        )
        .unwrap();
    });
}

fn save(work: &mut Workbench, force: bool) {
    work.update(|view, _, cx| {
        assert!(view.start_save(view.documents.active.unwrap(), false, force, cx))
    });
    work.settle();
}

fn external_write(path: &Path, bytes: &[u8]) {
    fs::write(path, bytes).unwrap();
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(42))
        .unwrap();
}

#[gpui::test]
fn history_opens_without_trust_or_a_repository(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let support = temp.path().join("support");
    fs::create_dir(&root).unwrap();
    let owner = open_shell(cx);
    attach(&owner, cx, &root, &support);
    owner.read_with(cx, |view, _| {
        assert_eq!(view.server_trust(), None);
        assert!(view.git.session.is_none());
    });
    assert_eq!(
        recorder(&owner, cx).history().root(),
        root.canonicalize().unwrap()
    );
    assert!(support.join("local-history/v1").is_dir());
    assert!(fs::read_dir(root).unwrap().next().is_none());
}

#[gpui::test]
fn projectless_workbench_has_no_recorder(cx: &mut TestAppContext) {
    let owner = open_shell(cx);
    owner.update(cx, |view, cx| view.sync_local_history(cx));
    cx.run_until_parked();
    owner.read_with(cx, |view, _| assert!(view.history_recorder().is_none()));
}

#[gpui::test]
fn switching_projects_drains_the_old_worker(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let first = temp.path().join("first");
    let second = temp.path().join("second");
    let support = temp.path().join("support");
    fs::create_dir(&first).unwrap();
    fs::create_dir(&second).unwrap();
    let owner = open_shell(cx);
    attach(&owner, cx, &first, &support);
    let old = recorder(&owner, cx);
    let old_store = old.history();
    let (release, waiting) = mpsc::channel();
    old.run(move |_, _| waiting.recv_timeout(Duration::from_secs(5)).unwrap());
    old.record(EventKind::Label, Some("Old project".into()), Vec::new());
    drop(old);
    let exits = owner.update(cx, |view, cx| view.kill_child_processes(cx));
    release.send(()).unwrap();
    futures::executor::block_on(futures::future::join_all(exits));
    assert_eq!(
        old_store.events().unwrap()[0].label.as_deref(),
        Some("Old project")
    );

    // Project switch replaces the workbench after its outstanding exits.
    let next = cx.add_window(Foundation::new).root(cx).unwrap();
    attach(&next, cx, &second, &support);
    assert_eq!(
        recorder(&next, cx).history().root(),
        second.canonicalize().unwrap()
    );
    assert!(recorder(&next, cx).history().events().unwrap().is_empty());
    owner.read_with(cx, |view, _| assert!(view.history_recorder().is_none()));
}

#[gpui::test]
fn retention_change_reopens_history_and_git_uses_the_setting(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let fixture = Fixture::new();
    fixture.commit_file(FILE, "newest");
    let path = fixture.root.join(FILE);
    let owner = open_shell(cx);
    attach(&owner, cx, &fixture.root, &fixture.support);
    let original = recorder(&owner, cx).history();
    let options = settings::load(
        &Settings::default(),
        Some(r#"{"localHistory.maxAgeDays":30}"#),
    );
    owner.update(cx, |view, cx| view.apply_settings(options, cx));
    cx.run_until_parked();
    let reopened = recorder(&owner, cx).history();
    assert!(!Arc::ptr_eq(&original, &reopened));

    let retention = Retention {
        max_age_days: 30,
        ..Retention::default()
    };
    let older = ProjectHistory::open_with_clock(&fixture.support, &fixture.root, retention, || {
        SystemTime::now() - Duration::from_secs(14 * 86400)
    })
    .unwrap();
    let recent = ProjectHistory::open(&fixture.support, &fixture.root, retention).unwrap();
    for (history, bytes) in [(older, b"older".as_slice()), (recent, b"newest")] {
        history
            .record(
                EventKind::Save,
                None,
                &[Capture::Content {
                    path: Path::new(FILE),
                    bytes,
                }],
            )
            .unwrap();
    }
    owner.update(cx, |view, cx| view.answer_folder_trust(true, cx));
    cx.run_until_parked();
    let git_before = owner.read_with(cx, |view, _| {
        let git = view.git.history(retention).expect("trusted Git session");
        assert_eq!(git.revisions(&path).unwrap().len(), 2);
        git
    });

    let options = settings::load(
        &Settings::default(),
        Some(r#"{"localHistory.maxAgeDays":3}"#),
    );
    owner.update(cx, |view, cx| view.apply_settings(options, cx));
    cx.run_until_parked();
    let retention = Retention {
        max_age_days: 3,
        ..retention
    };
    owner.read_with(cx, |view, _| {
        let git = view
            .git
            .history(retention)
            .expect("Git history after settings change");
        assert!(!Arc::ptr_eq(&git_before, &git));
        let revisions = git.revisions(&path).unwrap();
        assert_eq!(revisions.len(), 1);
        assert_eq!(git.content(&path, revisions[0].id).unwrap(), b"newest");
        view.git.session.as_ref().unwrap().drain();
    });
    cx.run_until_parked();
}

#[test]
fn history_settings_enforce_both_ranges() {
    let defaults = Settings::default();
    for (key, below, above, min, max) in [
        ("localHistory.maxAgeDays", 0, 366, 1, 365),
        ("localHistory.maxSizeMB", 15, 4097, 16, 4096),
    ] {
        for value in [below, above] {
            let source = format!(r#"{{"{key}":{value}}}"#);
            let error = settings::load(&defaults, Some(&source)).unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains(&format!("{key} must be between {min} and {max}"))
            );
        }
    }
}

#[gpui::test]
fn first_save_keeps_the_exact_disk_baseline_and_saved_bytes(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let path = work.write(FILE, b"before\r\n");
    work.open(&path);
    edit(&mut work, "after\n");
    save(&mut work, false);
    work.update(|view, _, _| view.flush_local_history_for_test(cx));
    assert_eq!(fs::read(path).unwrap(), b"after\r\n");
    assert_eq!(
        snapshots(&history(&work)),
        [
            (EventKind::Baseline, b"before\r\n".to_vec()),
            (EventKind::Save, b"after\r\n".to_vec()),
        ]
    );
}

#[gpui::test]
fn second_save_adds_one_revision_and_unchanged_text_adds_none(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let path = work.write(FILE, "one");
    work.open(&path);
    edit(&mut work, "two");
    save(&mut work, false);
    edit(&mut work, "three");
    save(&mut work, false);
    save(&mut work, false);
    assert_eq!(
        snapshots(&history(&work)),
        [
            (EventKind::Baseline, b"one".to_vec()),
            (EventKind::Save, b"two".to_vec()),
            (EventKind::Save, b"three".to_vec()),
        ]
    );
}

#[gpui::test]
fn refactor_save_keeps_the_baseline_and_saved_bytes(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    work.update(|view, _, cx| view.answer_folder_trust(false, cx));
    work.settle();
    let path = work.write(FILE, "old");
    work.open(&path);
    let plan = work.plan(json!({"documentChanges": [edit_file(&path, 3, "new", None)]}));
    work.apply(plan, "Rename");
    assert_eq!(fs::read(path).unwrap(), b"new");
    assert_eq!(
        snapshots(&history(&work)),
        [
            (EventKind::Refactor, b"old".to_vec()),
            (EventKind::Save, b"new".to_vec()),
        ]
    );
}

#[gpui::test]
fn conflicted_save_records_nothing_and_leaves_no_suppression(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let path = work.write(FILE, "before");
    work.open(&path);
    edit(&mut work, "attempt");
    external_write(&path, b"external");
    save(&mut work, false);
    let recorder = history(&work);
    assert!(snapshots(&recorder).is_empty());
    assert_eq!(fs::read(&path).unwrap(), b"external");
    external_write(&path, b"attempt");
    recorder.run(|history, expected| {
        assert!(
            history
                .record_watcher_changes(&[change()], expected)
                .unwrap()
                .is_some()
        );
    });
    assert_eq!(
        snapshots(&recorder),
        [(EventKind::External, b"attempt".to_vec())]
    );
}

#[gpui::test]
fn oversized_save_still_writes_without_recording(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let path = work.write(FILE, "small");
    work.open(&path);
    let large = "x".repeat(8 * 1024 * 1024 + 1);
    edit(&mut work, &large);
    save(&mut work, false);
    assert_eq!(fs::read(&path).unwrap(), large.as_bytes());
    assert!(snapshots(&history(&work)).is_empty());
}

#[gpui::test]
fn overwriting_invalid_utf8_on_disk_still_saves_without_recording(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let path = work.write(FILE, "before");
    work.open(&path);
    edit(&mut work, "fixed");
    external_write(&path, b"\xff");
    save(&mut work, true);
    assert_eq!(fs::read(path).unwrap(), b"fixed");
    assert!(snapshots(&history(&work)).is_empty());
}

fn change() -> ExternalChange {
    ExternalChange {
        path: FILE.into(),
        removed: false,
        before: None,
    }
}

#[gpui::test]
fn expected_save_write_suppresses_the_watcher_echo(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let path = work.write(FILE, "old");
    work.open(&path);
    edit(&mut work, "new");
    save(&mut work, false);
    let recorder = history(&work);
    flush(&recorder);

    // Move the newest revision away from the saved bytes so the store's
    // unchanged-content check cannot account for suppression.
    recorder.record(
        EventKind::Refactor,
        None,
        vec![(path, b"other revision".to_vec())],
    );
    recorder.run(|history, expected| {
        assert!(
            history
                .record_watcher_changes(&[change()], expected)
                .unwrap()
                .is_none()
        );
    });
    assert_eq!(snapshots(&recorder).len(), 3);
}

#[gpui::test]
fn save_keeps_external_bytes_even_when_a_watcher_job_is_queued(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let path = work.write(FILE, "old");
    work.open(&path);
    edit(&mut work, "first save");
    save(&mut work, false);
    let recorder = history(&work);
    flush(&recorder);

    external_write(&path, b"outside edit");
    let (release, waiting) = mpsc::channel();
    recorder.run(move |_, _| waiting.recv_timeout(Duration::from_secs(5)).unwrap());
    let (observed, observation) = mpsc::channel();
    recorder.run_external(move |history, expected| {
        observed
            .send(
                history
                    .record_watcher_changes(&[change()], expected)
                    .unwrap(),
            )
            .unwrap();
    });
    edit(&mut work, "second save");
    save(&mut work, true);
    assert_eq!(fs::read(path).unwrap(), b"second save");
    release.send(()).unwrap();
    assert_eq!(
        observation.recv_timeout(Duration::from_secs(5)).unwrap(),
        None
    );
    assert_eq!(
        snapshots(&recorder),
        [
            (EventKind::Baseline, b"old".to_vec()),
            (EventKind::Save, b"first save".to_vec()),
            (EventKind::External, b"outside edit".to_vec()),
            (EventKind::Save, b"second save".to_vec()),
        ]
    );
}

#[gpui::test]
fn symlinked_tmp_root_maps_saves_and_excludes_escaping_symlinks(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let root = temp.path().join("project");
    let outside = temp.path().join("outside");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join(FILE), b"outside").unwrap();
    std::os::unix::fs::symlink(outside.join(FILE), root.join("leaf.txt")).unwrap();
    std::os::unix::fs::symlink(&outside, root.join("escape")).unwrap();
    let mut work = Workbench::new(&root, cx);
    work.update(|view, _, cx| view.begin_folder_trust(temp.path().join("support"), cx));
    work.settle();
    let recorder = history(&work);
    let path = root.join(FILE);
    fs::write(&path, b"before").unwrap();
    assert_eq!(recorder.read_before(&path), Some(b"before".to_vec()));
    for rejected in [root.join("leaf.txt"), root.join("escape").join(FILE)] {
        assert!(recorder.read_before(&rejected).is_none());
        recorder.record(
            EventKind::Refactor,
            None,
            vec![(rejected, b"outside".to_vec())],
        );
    }
    work.open(&path.canonicalize().unwrap());
    edit(&mut work, "after");
    save(&mut work, false);
    assert_eq!(snapshots(&recorder).len(), 2);
}

fn events(recorder: &Recorder) -> Vec<Event> {
    flush(recorder);
    recorder.history().events().unwrap()
}

fn send_event(work: &mut Workbench, event: ProjectEvent) {
    work.update(|view, _, cx| {
        view.project.as_ref().unwrap().update(cx, |tree, cx| {
            tree.handle_watch_event(Ok(event), cx);
        });
    });
    work.settle();
}

fn send_changes<const N: usize>(work: &mut Workbench, paths: [(&str, ChangeKind); N]) {
    send_event(
        work,
        ProjectEvent::Changes(
            paths
                .into_iter()
                .map(|(path, kind)| ProjectChange {
                    path: path.into(),
                    kind,
                })
                .collect(),
        ),
    );
}

fn seed(recorder: &Recorder, path: &str, bytes: &[u8]) {
    recorder
        .history()
        .record(
            EventKind::Save,
            None,
            &[Capture::Content {
                path: Path::new(path),
                bytes,
            }],
        )
        .unwrap();
}

#[gpui::test]
fn a_synthetic_watcher_batch_records_one_external_group(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let recorder = history(&work);
    seed(&recorder, FILE, b"old");
    seed(&recorder, "other.txt", b"older");
    work.write(FILE, "new");
    work.write("other.txt", "newer");
    send_changes(
        &mut work,
        [
            (FILE, ChangeKind::Changed),
            ("other.txt", ChangeKind::Changed),
        ],
    );
    let events = events(&recorder);
    let external = &events[2..];
    assert_eq!(external.len(), 2);
    assert_eq!(external[0].group, external[1].group);
    assert!(
        external
            .iter()
            .all(|event| event.kind == EventKind::External && event.object.is_some())
    );
}

#[gpui::test]
fn watcher_paths_stay_relative_and_skip_symlinks_under_tmp(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let root = temp.path().join("project");
    let outside = temp.path().join("outside");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join(FILE), "outside").unwrap();
    std::os::unix::fs::symlink(outside.join(FILE), root.join("leaf.txt")).unwrap();
    std::os::unix::fs::symlink(&outside, root.join("escape")).unwrap();
    let mut work = Workbench::new(&root, cx);
    work.update(|view, _, cx| view.begin_folder_trust(temp.path().join("support"), cx));
    work.settle();
    let path = work.write(FILE, "inside");
    work.open(&path);
    external_write(&path, b"changed");
    send_changes(
        &mut work,
        [
            (FILE, ChangeKind::Changed),
            ("leaf.txt", ChangeKind::Changed),
            ("escape/notes.txt", ChangeKind::Changed),
        ],
    );
    assert_eq!(
        snapshots(&history(&work)),
        [
            (EventKind::Baseline, b"inside".to_vec()),
            (EventKind::External, b"changed".to_vec()),
        ]
    );
}

#[gpui::test]
fn rescan_and_empty_batch_leave_history_empty(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let recorder = history(&work);
    work.write(FILE, "outside");
    send_event(&mut work, ProjectEvent::Rescan);
    send_event(&mut work, ProjectEvent::Changes(vec![]));
    assert!(events(&recorder).is_empty());
}

#[gpui::test]
fn save_echo_delivered_through_the_tree_is_consumed(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let path = work.write(FILE, "old");
    work.open(&path);
    edit(&mut work, "new");
    save(&mut work, false);
    let recorder = history(&work);
    recorder.record(
        EventKind::Refactor,
        None,
        vec![(path, b"another revision".to_vec())],
    );
    send_changes(&mut work, [(FILE, ChangeKind::Changed)]);
    assert_eq!(
        snapshots(&recorder)
            .iter()
            .map(|(kind, _)| *kind)
            .collect::<Vec<_>>(),
        [EventKind::Baseline, EventKind::Save, EventKind::Refactor]
    );
}

#[gpui::test]
fn external_edit_keeps_the_clean_open_buffer_as_baseline(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let path = work.write(FILE, "old");
    work.open(&path);
    external_write(&path, b"external");
    send_changes(&mut work, [(FILE, ChangeKind::Changed)]);
    assert_eq!(
        snapshots(&history(&work)),
        [
            (EventKind::Baseline, b"old".to_vec()),
            (EventKind::External, b"external".to_vec())
        ]
    );
}

#[gpui::test]
fn external_edit_never_uses_the_dirty_buffer_as_baseline(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let path = work.write(FILE, "old");
    work.open(&path);
    edit(&mut work, "unsaved");
    external_write(&path, b"external");
    send_changes(&mut work, [(FILE, ChangeKind::Changed)]);
    assert_eq!(
        snapshots(&history(&work)),
        [(EventKind::External, b"external".to_vec())]
    );
}

#[gpui::test]
fn watcher_for_a_never_recorded_closed_file_keeps_successive_edits(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let path = work.write(FILE, "v1");
    external_write(&path, b"v2");
    send_changes(&mut work, [(FILE, ChangeKind::Changed)]);
    external_write(&path, b"v3");
    send_changes(&mut work, [(FILE, ChangeKind::Changed)]);
    let recorder = history(&work);
    assert_eq!(
        snapshots(&recorder),
        [
            (EventKind::External, b"v2".to_vec()),
            (EventKind::External, b"v3".to_vec()),
        ],
        "both external revisions must be recoverable",
    );
    let events = events(&recorder);
    assert_eq!(events.len(), 2);
    assert!(
        events
            .iter()
            .all(|event| event.path.as_deref() == Some(Path::new(FILE)))
    );
}

#[gpui::test]
fn watcher_for_a_never_recorded_closed_file_keeps_its_deletion(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let path = work.write(FILE, "untouched");
    fs::remove_file(path).unwrap();
    send_changes(&mut work, [(FILE, ChangeKind::Removed)]);
    let events = events(&history(&work));
    assert_eq!(
        events.len(),
        1,
        "the watcher must record an untracked deletion"
    );
    assert_eq!(events[0].kind, EventKind::Delete);
    assert_eq!(events[0].path.as_deref(), Some(Path::new(FILE)));
    assert!(events[0].object.is_none());
}

#[gpui::test]
fn a_removed_file_keeps_its_last_revision(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let path = work.write(FILE, "before removal");
    let recorder = history(&work);
    seed(&recorder, FILE, b"before removal");
    fs::remove_file(path).unwrap();
    send_changes(&mut work, [(FILE, ChangeKind::Removed)]);
    let events = events(&recorder);
    assert_eq!(events.len(), 2);
    assert_eq!(events[1].kind, EventKind::Delete);
    assert_eq!(events[1].object, events[0].object);
}

#[gpui::test]
fn five_thousand_watcher_paths_queue_path_only_work(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let recorder = history(&work);
    let path = work.write(FILE, "old");
    work.open(&path);
    seed(&recorder, FILE, b"old");
    external_write(&path, b"outside");
    let paths: Vec<_> = (1..5000)
        .map(|index| {
            let path = format!("changed-{index}.txt");
            work.write(&path, "outside");
            path
        })
        .collect();
    let changes = std::iter::once(FILE.to_owned())
        .chain(paths)
        .map(|path| ProjectChange {
            path: path.into(),
            kind: ChangeKind::Changed,
        })
        .collect();
    let (release, waiting) = mpsc::channel();
    recorder.run(move |_, _| waiting.recv_timeout(Duration::from_secs(5)).unwrap());
    send_event(&mut work, ProjectEvent::Changes(changes));
    let before = recorder.history().events().unwrap();
    release.send(()).unwrap();
    assert_eq!(before.len(), 1);
    let events = events(&recorder);
    let bulk = &events[1..];
    assert_eq!(bulk.len(), 5000);
    assert!(bulk.iter().all(|event| event.group == bulk[0].group
        && event.kind == EventKind::External
        && event.object.is_none()));
}

fn allow_refactoring(work: &mut Workbench) {
    work.update(|view, _, cx| view.answer_folder_trust(false, cx));
    work.settle();
}

#[gpui::test]
fn refactor_records_one_labeled_group_with_both_images(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    allow_refactoring(&mut work);
    let first = work.write(FILE, "old");
    let second = work.write("other.txt", "older");
    let plan = work.plan(json!({"documentChanges": [
        edit_file(&first, 3, "new", None), edit_file(&second, 5, "newer", None)
    ]}));
    work.apply(plan, "Rename symbol");
    let recorder = history(&work);
    let lines = events(&recorder);
    assert_eq!(lines.len(), 4);
    assert!(lines.iter().all(|line| line.kind == EventKind::Refactor
        && line.group == lines[0].group
        && line.label.as_deref() == Some("Rename symbol")));
    let originals: std::collections::BTreeMap<_, _> = lines[..2]
        .iter()
        .map(|line| {
            (
                line.path.clone().unwrap(),
                recorder
                    .history()
                    .content(line.object.as_deref().unwrap(), line.len)
                    .unwrap(),
            )
        })
        .collect();
    assert_eq!(
        originals,
        [
            (PathBuf::from(FILE), b"old".to_vec()),
            (PathBuf::from("other.txt"), b"older".to_vec())
        ]
        .into()
    );
    let after: std::collections::BTreeMap<_, _> = lines[2..]
        .iter()
        .map(|line| {
            (
                line.path.clone().unwrap(),
                recorder
                    .history()
                    .content(line.object.as_deref().unwrap(), line.len)
                    .unwrap(),
            )
        })
        .collect();
    assert_eq!(
        after,
        [
            (PathBuf::from(FILE), b"new".to_vec()),
            (PathBuf::from("other.txt"), b"newer".to_vec())
        ]
        .into()
    );
}

#[gpui::test]
fn a_closed_refactor_write_is_not_recorded_again_by_the_watcher(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    allow_refactoring(&mut work);
    let path = work.write(FILE, "old");
    let plan = work.plan(json!({"documentChanges": [edit_file(&path, 3, "new", None)]}));
    work.apply(plan, "Rename symbol");
    assert_eq!(fs::read(&path).unwrap(), b"new");
    send_changes(&mut work, [(FILE, ChangeKind::Changed)]);
    let recorder = history(&work);
    let group = events(&recorder);
    assert!(
        group
            .iter()
            .all(|event| event.kind == EventKind::Refactor && event.group == group[0].group)
    );
    use crate::state::local_history::{Row, Scope, Select, folder_rows};
    let changes = crate::state::recent_changes::rows(&group);
    assert_eq!(
        changes[0].target,
        (Scope::File(FILE.into()), Select::Revision(group[0].id)),
        "Recent Changes must show the operation's before revision",
    );
    let rows = folder_rows(&group, Path::new(""));
    let [Row::Group { files, .. }] = rows.as_slice() else {
        panic!("expected a single operation group");
    };
    assert_eq!(files[0].revision.as_ref().unwrap().revision.id, group[0].id);
    external_write(&path, b"outside");
    send_changes(&mut work, [(FILE, ChangeKind::Changed)]);
    assert_eq!(
        snapshots(&recorder),
        [
            (EventKind::Refactor, b"old".to_vec()),
            (EventKind::Refactor, b"new".to_vec()),
            (EventKind::External, b"outside".to_vec()),
        ],
        "history must keep the refactor's published bytes",
    );
}

#[gpui::test]
fn a_closed_refactor_write_followed_by_save_is_never_external(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    allow_refactoring(&mut work);
    let path = work.write(FILE, "old");
    let plan = work.plan(json!({"documentChanges": [edit_file(&path, 3, "new", None)]}));
    work.apply(plan, "Rename symbol");
    work.open(&path);
    edit(&mut work, "saved");
    save(&mut work, false);
    assert_eq!(fs::read(path).unwrap(), b"saved");
    assert!(
        events(&history(&work))
            .iter()
            .all(|event| event.kind != EventKind::External),
        "saving after a closed refactor must not invent an External event",
    );
}

#[gpui::test]
fn refactor_file_rename_records_a_rename_and_suppresses_its_echo(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    allow_refactoring(&mut work);
    let old = work.write(FILE, "old");
    let new = work.root.join("renamed.txt");
    let plan = work.plan(json!({"documentChanges": [
        edit_file(&old, 3, "new", None),
        {"kind": "rename", "oldUri": uri(&old), "newUri": uri(&new)}
    ]}));
    work.apply(plan, "Move file");
    assert_eq!(fs::read(new).unwrap(), b"new");
    send_changes(
        &mut work,
        [
            (FILE, ChangeKind::Removed),
            ("renamed.txt", ChangeKind::Changed),
        ],
    );
    let lines = events(&history(&work));
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0].kind, EventKind::Refactor);
    assert_eq!(lines[1].kind, EventKind::Refactor);
    assert_eq!(lines[1].group, lines[0].group);
    assert_eq!(lines[2].kind, EventKind::Rename);
    assert_eq!(lines[2].group, lines[0].group);
    assert_eq!(lines[2].from.as_deref(), Some(Path::new(FILE)));
    assert_eq!(lines[2].path.as_deref(), Some(Path::new("renamed.txt")));
}

#[gpui::test]
fn refactor_rejected_at_begin_records_no_group(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    allow_refactoring(&mut work);
    let path = work.write(FILE, "old");
    let id = work.open(&path);
    let plan = work.plan(json!({"documentChanges": [edit_file(&path, 3, "new", None)]}));
    edit(&mut work, "newer unsaved text");
    work.apply(plan, "Stale rename");
    assert_eq!(work.text(id), "newer unsaved text");
    assert_eq!(fs::read(path).unwrap(), b"old");
    assert!(
        events(&history(&work)).is_empty(),
        "a rejected plan must not leave a history group"
    );
}

#[gpui::test]
fn a_revert_origin_records_revert_and_suppresses_its_echo(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    allow_refactoring(&mut work);
    let path = work.write(FILE, "old");
    let plan = work.plan(json!({"documentChanges": [edit_file(&path, 3, "new", None)]}));
    work.update(|view, _, cx| {
        let mut origin = Origin::new("Revert to revision");
        origin.history = HistoryMark::Revert;
        view.apply_refactor(plan, origin, false, cx);
    });
    work.until("revert did not finish", |work| {
        !work.read(|view, _| view.file_operation)
    });
    assert_eq!(fs::read(path).unwrap(), b"new");
    send_changes(&mut work, [(FILE, ChangeKind::Changed)]);
    assert_eq!(
        snapshots(&history(&work)),
        [
            (EventKind::Revert, b"old".to_vec()),
            (EventKind::Revert, b"new".to_vec())
        ]
    );
}

#[gpui::test]
fn a_closed_history_revert_does_not_record_its_watcher_echo(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (_temp, mut work) = fixture(cx);
    allow_refactoring(&mut work);
    let path = work.write(FILE, "current");
    let recorder = history(&work);
    seed(&recorder, FILE, b"revision");
    work.update(|view, window, cx| {
        use crate::state::local_history::Scope;
        view.open_local_history_tab(Scope::File(FILE.into()), None, cx)
            .unwrap();
        view.focus_editor(window, cx);
    });
    work.settle();
    work.visual
        .dispatch_action(crate::actions::RevertToRevision);
    work.until("revert did not finish", |work| {
        !work.read(|view, _| view.file_operation)
    });
    assert_eq!(fs::read(path).unwrap(), b"revision");
    send_changes(&mut work, [(FILE, ChangeKind::Changed)]);
    let events = events(&recorder);
    assert_eq!(
        events
            .iter()
            .filter(|event| event.kind == EventKind::Revert)
            .count(),
        2
    );
    assert!(!events.iter().any(|event| event.kind == EventKind::External));
    let reverts: Vec<_> = events
        .iter()
        .filter(|event| event.kind == EventKind::Revert)
        .collect();
    assert_eq!(reverts[0].group, reverts[1].group);
    assert_eq!(
        snapshots(&recorder),
        [
            (EventKind::Save, b"revision".to_vec()),
            (EventKind::Revert, b"current".to_vec()),
            (EventKind::Revert, b"revision".to_vec()),
        ]
    );
}

#[gpui::test]
fn restoring_a_closed_file_suppresses_the_creation_echo(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    allow_refactoring(&mut work);
    let path = work.root.join(FILE);
    let plan = work.plan(json!({"documentChanges": [
        {"kind": "create", "uri": uri(&path)},
        edit_file(&path, 0, "restored", None)
    ]}));
    work.update(|view, _, cx| {
        let mut origin = Origin::new("Restore file");
        origin.history = HistoryMark::Revert;
        view.start_refactor(plan, origin, cx);
    });
    work.until("restore did not finish", |work| {
        !work.read(|view, _| view.file_operation)
    });
    assert_eq!(fs::read(path).unwrap(), b"restored");
    send_changes(&mut work, [(FILE, ChangeKind::Changed)]);
    assert!(
        events(&history(&work))
            .iter()
            .all(|event| event.kind != EventKind::External)
    );
}

fn plain_rename(work: &mut Workbench, old: &str, new: &str) {
    let from = work.root.join(old);
    let to = work.root.join(new);
    work.update(|view, _, cx| view.request_tree_rename(from, to.clone(), false, false, cx));
    work.until("tree rename did not finish", |work| {
        !work.read(|view, _| view.file_operation)
    });
    assert!(to.exists());
}

#[gpui::test]
fn plain_rename_captures_an_untouched_closed_file(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    work.write(FILE, b"original bytes");
    fs::create_dir(work.root.join("moved")).unwrap();
    let destination = "moved/renamed.txt";
    plain_rename(&mut work, FILE, destination);
    let recorder = history(&work);
    let lines = events(&recorder);
    let store = recorder.history();
    let revisions = store.revisions(Path::new(destination)).unwrap();
    assert_eq!(
        revisions.len(),
        1,
        "the renamed path must have its original revision"
    );
    let revision = &revisions[0];
    assert_eq!(
        store
            .content(&revision.object, revision.revision.len)
            .unwrap(),
        b"original bytes"
    );
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[1].kind, EventKind::Rename);
    assert_eq!(lines[0].group, lines[1].group);
}

#[gpui::test]
fn plain_rename_preserves_history_and_suppresses_both_echo_paths(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let recorder = history(&work);
    work.write(FILE, "before");
    seed(&recorder, FILE, b"before");
    plain_rename(&mut work, FILE, "renamed.txt");
    send_changes(
        &mut work,
        [
            (FILE, ChangeKind::Removed),
            ("renamed.txt", ChangeKind::Changed),
        ],
    );
    let lines = events(&recorder);
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[1].kind, EventKind::Rename);
    assert_eq!(
        recorder
            .history()
            .revisions(Path::new("renamed.txt"))
            .unwrap()[0]
            .revision
            .id,
        lines[0].id
    );
    fs::write(work.root.join("renamed.txt"), b"outside after the echo").unwrap();
    send_changes(&mut work, [("renamed.txt", ChangeKind::Changed)]);
    assert_eq!(events(&recorder).last().unwrap().kind, EventKind::External);
}

#[gpui::test]
fn a_folder_rename_preserves_descendant_history(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let recorder = history(&work);
    fs::create_dir(work.root.join("before")).unwrap();
    work.write("before/child.txt", "original");
    seed(&recorder, "before/child.txt", b"original");
    plain_rename(&mut work, "before", "after");
    send_changes(
        &mut work,
        [
            ("before", ChangeKind::Removed),
            ("after/child.txt", ChangeKind::Changed),
        ],
    );
    let lines = events(&recorder);
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[1].kind, EventKind::Rename);
    let revisions = recorder
        .history()
        .revisions(Path::new("after/child.txt"))
        .unwrap();
    assert_eq!(revisions.len(), 1);
    assert_eq!(revisions[0].revision.id, lines[0].id);
    send_changes(&mut work, [("after/child.txt", ChangeKind::Changed)]);
    assert_eq!(events(&recorder), lines);
}

fn move_to_test_trash(work: &mut Workbench, temp: &tempfile::TempDir, name: &str) {
    allow_refactoring(work);
    let trash = temp.path().join("test-trash");
    fs::create_dir(&trash).unwrap();
    let path = work.root.join(name);
    work.update(|view, _, cx| {
        view.test_trash_directory = Some(trash.clone());
        view.request_trash(path, cx);
    });
    work.until("Trash did not finish", |work| {
        !work.read(|view, _| view.file_operation)
    });
    assert!(trash.join(name).exists());
}

#[gpui::test]
fn moving_a_file_to_trash_records_its_bytes_and_a_single_delete(cx: &mut TestAppContext) {
    let (temp, mut work) = fixture(cx);
    work.write(FILE, "recover this");
    move_to_test_trash(&mut work, &temp, FILE);
    send_changes(&mut work, [(FILE, ChangeKind::Removed)]);
    let recorder = history(&work);
    let lines = events(&recorder);
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0].kind, EventKind::Baseline);
    assert_eq!(lines[1].kind, EventKind::Delete);
    assert_eq!(lines[0].group, lines[1].group);
    assert_eq!(lines[0].object, lines[1].object);
    assert_eq!(
        recorder
            .history()
            .content(lines[1].object.as_deref().unwrap(), lines[1].len)
            .unwrap(),
        b"recover this"
    );
}

#[gpui::test]
fn trash_skips_snapshots_for_a_folder_of_more_than_a_thousand_files(cx: &mut TestAppContext) {
    let (temp, mut work) = fixture(cx);
    fs::create_dir(work.root.join("large")).unwrap();
    for index in 0..1001 {
        work.write(&format!("large/{index}.txt"), "file");
    }
    move_to_test_trash(&mut work, &temp, "large");
    assert!(events(&history(&work)).is_empty());
}

#[gpui::test]
fn trashing_a_folder_too_large_to_snapshot_still_records_each_deletion(cx: &mut TestAppContext) {
    let (temp, mut work) = fixture(cx);
    let recorder = history(&work);
    fs::create_dir(work.root.join("big")).unwrap();
    let paths: Vec<_> = (0..1001).map(|index| format!("big/{index}.txt")).collect();
    for path in &paths {
        work.write(path, "file");
    }
    let captures: Vec<_> = paths
        .iter()
        .map(|path| Capture::Content {
            path: Path::new(path),
            bytes: b"file",
        })
        .collect();
    recorder
        .history()
        .record(EventKind::Save, None, &captures)
        .unwrap();
    move_to_test_trash(&mut work, &temp, "big");
    send_changes(&mut work, [("big", ChangeKind::Removed)]);
    let deleted = events(&recorder)
        .into_iter()
        .filter(|event| event.kind == EventKind::Delete)
        .filter_map(|event| event.path)
        .collect::<std::collections::HashSet<_>>();
    assert!(deleted.contains(Path::new("big/0.txt")));
    assert_eq!(deleted.len(), 1001);
}

#[gpui::test]
fn the_trash_snapshot_keeps_at_most_the_byte_budget_and_labels_the_rest(cx: &mut TestAppContext) {
    let (_temp, work) = fixture(cx);
    let recorder = history(&work);
    fs::create_dir(work.root.join("dumps")).unwrap();
    for index in 0..12 {
        let mut text = format!("dump {index}\n").into_bytes();
        text.resize(7 * 1024 * 1024, b'x');
        work.write(&format!("dumps/{index:02}.log"), text);
    }
    recorder
        .snapshot_trash(&work.root.join("dumps"))
        .unwrap()
        .saved();
    let lines = events(&recorder);
    let kept: u64 = lines
        .iter()
        .filter(|event| event.kind == EventKind::Baseline)
        .map(|event| event.len)
        .sum();
    assert!(kept <= 64 * 1024 * 1024, "{kept} bytes kept");
    assert_eq!(
        lines
            .iter()
            .filter(|event| event.kind == EventKind::Baseline)
            .count(),
        9
    );
    assert!(
        lines.iter().any(|event| event.kind == EventKind::Label
            && event.label.as_deref() == Some("Move to Trash (3 files not stored)")),
        "the omitted files must be labelled"
    );
    let deleted: std::collections::HashSet<_> = lines
        .iter()
        .filter(|event| event.kind == EventKind::Delete)
        .filter_map(|event| event.path.clone())
        .collect();
    assert_eq!(deleted.len(), 12);
}

#[gpui::test]
fn watcher_subscription_follows_the_current_project(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let first = temp.path().join("first");
    let second = temp.path().join("second");
    fs::create_dir(&first).unwrap();
    fs::create_dir(&second).unwrap();
    fs::write(first.join(FILE), "first").unwrap();
    fs::write(second.join(FILE), "second").unwrap();
    let owner = open_shell(cx);
    let support = temp.path().join("support");
    attach(&owner, cx, &first, &support);
    let old_tree = owner.read_with(cx, |view, _| view.project.clone().unwrap());
    let old_recorder = recorder(&owner, cx);
    attach(&owner, cx, &second, &support);
    let new_tree = owner.read_with(cx, |view, _| view.project.clone().unwrap());
    let new_recorder = recorder(&owner, cx);
    let deliver = |tree: &Entity<crate::tree::ProjectTree>, cx: &mut TestAppContext| {
        tree.update(cx, |tree, cx| {
            tree.handle_watch_event(
                Ok(ProjectEvent::Changes(vec![ProjectChange {
                    path: FILE.into(),
                    kind: ChangeKind::Changed,
                }])),
                cx,
            )
        });
        cx.run_until_parked();
    };
    deliver(&old_tree, cx);
    assert!(new_recorder.history().events().unwrap().is_empty());
    deliver(&new_tree, cx);
    let lines = events(&new_recorder);
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].path.as_deref(), Some(Path::new(FILE)));
    assert!(old_recorder.history().events().unwrap().is_empty());
}

#[gpui::test]
fn replace_in_files_suppresses_the_echo_of_exact_mixed_line_endings(cx: &mut TestAppContext) {
    use crate::state::find_results::TextQuery;

    cx.executor().allow_parking();
    let (_temp, mut work) = fixture(cx);
    allow_refactoring(&mut work);
    let path = work.write(FILE, b"hit\r\nkeep\nhit\r\n");
    let recorder = history(&work);
    seed(&recorder, FILE, b"hit\r\nkeep\nhit\r\n");
    work.update(|view, window, cx| {
        view.begin_text_find(
            TextQuery {
                pattern: "hit".into(),
                replace: Some("new".into()),
                ..TextQuery::default()
            },
            window,
            cx,
        );
        view.start_text_find(cx);
    });
    let clock = cx.executor().clone();
    work.until("search did not finish", |work| {
        clock.advance_clock(Duration::from_millis(32));
        work.read(|view, _| view.find_replace_all_ready())
    });
    work.update(|view, window, cx| view.request_find_replace(true, window, cx));
    work.update(|view, window, cx| view.confirm_find_replace(window, cx));
    work.until("closed replacements did not finish", |work| {
        !work.read(|view, _| view.find_window.replace.running.is_some())
    });
    assert_eq!(fs::read(path).unwrap(), b"new\r\nkeep\nnew\r\n");
    send_changes(&mut work, [(FILE, ChangeKind::Changed)]);
    let lines = events(&recorder);
    assert_eq!(
        lines.len(),
        3,
        "Replace in Files must publish a group with both images"
    );
    assert_eq!(lines[1].label.as_deref(), Some("Replace in Files"));
    assert_eq!(lines[1].group, lines[2].group);
    assert_eq!(
        snapshots(&recorder),
        [
            (EventKind::Save, b"hit\r\nkeep\nhit\r\n".to_vec()),
            (EventKind::Refactor, b"hit\r\nkeep\nhit\r\n".to_vec()),
            (EventKind::Refactor, b"new\r\nkeep\nnew\r\n".to_vec()),
        ],
    );
}

mod vcs {
    use super::*;
    use crate::{
        git::GitSession,
        hunk_popup::Operation,
        state::{
            dialog::Choice,
            merge::{Choice as ChunkChoice, PaneSide},
            vcs::SyncOperation,
        },
    };

    const SWITCHED: &str = "switched.txt";

    fn workbench(git: &Fixture, cx: &mut TestAppContext, record: bool) -> Workbench {
        cx.executor().allow_parking();
        let mut work = Workbench::new(&git.root, cx);
        let git_dir = tempest_git::discover(&git.root).unwrap().git_dir;
        let session = GitSession::start(git.open(), &git_dir, &git.support, false).unwrap();
        work.update(|view, _, cx| {
            if record {
                view.begin_git_trust(git.support.clone());
            }
            view.install_git_session(session, cx);
            view.sync_local_history(cx);
        });
        drain_git(&mut work);
        assert_eq!(
            work.read(|view, _| view.history_recorder().is_some()),
            record
        );
        work
    }

    fn drain_git(work: &mut Workbench) {
        work.read(|view, _| view.git.session.as_ref().unwrap().drain());
        work.settle();
    }

    fn dirty_repo() -> Fixture {
        let git = Fixture::new();
        git.commit_file(FILE, "committed\n");
        fs::write(git.root.join(FILE), "dirty\n").unwrap();
        git
    }

    fn mutate(work: &mut Workbench) {
        let (started, wait) = mpsc::channel();
        work.update(|view, _, _| {
            assert!(view.git_mutation(
                "Checkout",
                false,
                move |_, _, _| {
                    started.send(()).unwrap();
                    Ok::<_, tempest_git::GitError>(())
                },
                |_, result, _| result.unwrap(),
            ));
        });
        wait.recv_timeout(Duration::from_secs(30)).unwrap();
        drain_git(work);
    }

    #[gpui::test]
    fn checkout_snapshots_one_group_before_the_job_changes_the_worktree(cx: &mut TestAppContext) {
        let git = Fixture::new();
        git.commit_file(FILE, "committed\n");
        git.commit_file("staged.txt", "committed\n");
        git.commit_file(SWITCHED, "main\n");
        git.git(&["switch", "-c", "topic"]);
        git.commit_file(SWITCHED, "topic\n");
        git.git(&["switch", "main"]);
        let mut work = workbench(&git, cx, true);
        work.write(FILE, "unstaged\n");
        work.write("staged.txt", "staged\n");
        git.git(&["add", "staged.txt"]);
        work.write("untracked.txt", "untracked\n");

        let recorder = history(&work);
        let store = recorder.history();
        let (release, waiting) = mpsc::channel();
        recorder.run(move |_, _| {
            let _ = waiting.recv_timeout(Duration::from_secs(15));
        });
        work.update(|view, _, _| {
            assert!(view.git_mutation(
                "Checkout",
                false,
                move |repo, _, _| {
                    assert_eq!(fs::read(repo.worktree().join(SWITCHED)).unwrap(), b"main\n");
                    let entries = store.events().unwrap();
                    assert_eq!(entries.len(), 3);
                    for (entry, (path, bytes)) in entries.iter().zip([
                        (FILE, b"unstaged\n".as_slice()),
                        ("staged.txt", b"staged\n"),
                        ("untracked.txt", b"untracked\n"),
                    ]) {
                        assert_eq!(entry.kind, EventKind::Vcs);
                        assert_eq!(entry.group, entries[0].group);
                        assert_eq!(entry.label.as_deref(), Some("Before Checkout"));
                        assert_eq!(entry.path.as_deref(), Some(Path::new(path)));
                        assert_eq!(
                            store
                                .content(entry.object.as_deref().unwrap(), entry.len)
                                .unwrap(),
                            bytes
                        );
                    }
                    repo.switch("topic")
                },
                |_, result, _| result.unwrap(),
            ));
        });
        drain_git(&mut work);
        release.send(()).unwrap();
        assert_eq!(fs::read(git.root.join(SWITCHED)).unwrap(), b"topic\n");
    }

    fn sync(work: &mut Workbench, operation: SyncOperation) {
        work.update(|view, _, cx| {
            view.start_vcs_sync(operation, cx);
            assert_eq!(view.vcs_sync_operation(), Some(operation));
        });
        drain_git(work);
        assert_eq!(work.read(|view, _| view.vcs_sync_operation()), None);
    }

    #[gpui::test]
    fn update_snapshots_dirty_files_but_fetch_and_push_do_not(cx: &mut TestAppContext) {
        let git = dirty_repo();
        git.bare_remote();
        git.git(&["push", "--set-upstream", "origin", "main"]);
        let mut work = workbench(&git, cx, true);
        let recorder = history(&work);
        sync(&mut work, SyncOperation::Fetch);
        sync(&mut work, SyncOperation::Push);
        assert!(events(&recorder).is_empty());

        sync(&mut work, SyncOperation::Update);
        let entries = events(&recorder);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].kind, EventKind::Vcs);
        assert_eq!(entries[0].label.as_deref(), Some("Before Update Project"));
        assert_eq!(entries[0].path.as_deref(), Some(Path::new(FILE)));
    }

    #[gpui::test]
    fn checkout_of_a_clean_worktree_records_nothing(cx: &mut TestAppContext) {
        let git = Fixture::new();
        git.commit_file(FILE, "clean\n");
        let mut work = workbench(&git, cx, true);
        mutate(&mut work);
        assert!(events(&history(&work)).is_empty());
    }

    #[gpui::test]
    fn checkout_skips_gitignored_files(cx: &mut TestAppContext) {
        let git = dirty_repo();
        git.commit_file(".gitignore", "ignored.txt\n");
        let mut work = workbench(&git, cx, true);
        work.write("ignored.txt", "ignored\n");
        mutate(&mut work);
        assert_eq!(
            snapshots(&history(&work)),
            [(EventKind::Vcs, b"dirty\n".to_vec())]
        );
    }

    #[gpui::test]
    fn checkout_skips_modified_binary_and_symlink_entries(cx: &mut TestAppContext) {
        let git = dirty_repo();
        git.commit_file("data.bin", "previous\n");
        let mut work = workbench(&git, cx, true);
        work.write("data.bin", b"binary\0");
        std::os::unix::fs::symlink(&git.support, git.root.join("escape")).unwrap();
        mutate(&mut work);
        assert_eq!(
            snapshots(&history(&work)),
            [(EventKind::Vcs, b"dirty\n".to_vec())]
        );
    }

    #[gpui::test]
    fn checkout_captures_a_staged_deletion_with_working_bytes_once(cx: &mut TestAppContext) {
        let git = Fixture::new();
        git.commit_file(FILE, "kept on disk\n");
        git.git(&["rm", "--cached", FILE]);
        let mut work = workbench(&git, cx, true);
        mutate(&mut work);
        assert_eq!(
            snapshots(&history(&work)),
            [(EventKind::Vcs, b"kept on disk\n".to_vec())]
        );
    }

    #[gpui::test]
    fn checkout_labels_a_file_even_when_its_revision_is_unchanged(cx: &mut TestAppContext) {
        let git = dirty_repo();
        let mut work = workbench(&git, cx, true);
        let recorder = history(&work);
        seed(&recorder, FILE, b"dirty\n");
        mutate(&mut work);
        let entries = events(&recorder);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[1].kind, EventKind::Vcs);
        assert_eq!(entries[0].id, entries[1].id);
        assert_eq!(entries[1].label.as_deref(), Some("Before Checkout"));
    }

    #[gpui::test]
    fn checkout_caps_files_and_keeps_tracked_changes_first(cx: &mut TestAppContext) {
        let git = dirty_repo();
        let mut work = workbench(&git, cx, true);
        for index in 0..501 {
            work.write(&format!("generated-{index:03}.txt"), "generated\n");
        }
        mutate(&mut work);
        let entries = events(&history(&work));
        assert_eq!(entries.len(), 501);
        assert_eq!(entries[0].path.as_deref(), Some(Path::new(FILE)));
        assert!(
            entries[..500]
                .iter()
                .all(|entry| entry.group == entries[0].group)
        );
        assert_eq!(entries[500].kind, EventKind::Label);
        assert_eq!(
            entries[500].label.as_deref(),
            Some("Before Checkout (2 files not stored)")
        );
    }

    #[gpui::test]
    fn checkout_caps_total_captured_bytes(cx: &mut TestAppContext) {
        let git = Fixture::new();
        git.commit_file("tracked.txt", "committed\n");
        let mut work = workbench(&git, cx, true);
        let bytes = vec![b'x'; 8 * 1024 * 1024];
        work.write("tracked.txt", &bytes);
        for index in 0..8 {
            work.write(&format!("generated-{index}.txt"), &bytes);
        }
        mutate(&mut work);
        let entries = events(&history(&work));
        assert_eq!(entries.len(), 9);
        assert_eq!(entries[0].path.as_deref(), Some(Path::new("tracked.txt")));
        assert_eq!(
            entries[..8].iter().map(|entry| entry.len).sum::<u64>(),
            64 * 1024 * 1024
        );
        assert_eq!(entries[8].kind, EventKind::Label);
        assert_eq!(
            entries[8].label.as_deref(),
            Some("Before Checkout (1 files not stored)")
        );
    }

    #[gpui::test]
    fn checkout_runs_without_a_recorder(cx: &mut TestAppContext) {
        let git = dirty_repo();
        git.git(&["branch", "topic"]);
        let mut work = workbench(&git, cx, false);
        work.update(|view, _, _| {
            assert!(view.git_mutation(
                "Checkout",
                false,
                |repo, _, _| repo.switch("topic"),
                |_, result, _| result.unwrap(),
            ));
        });
        drain_git(&mut work);
        assert_eq!(git.git(&["branch", "--show-current"]), "topic");
    }

    fn assert_vcs_images(
        recorder: &Recorder,
        label: &str,
        path: &str,
        before: &[u8],
        after: &[u8],
    ) {
        let store = recorder.history();
        let entries = events(recorder);
        assert!(
            !entries
                .iter()
                .any(|event| event.kind == EventKind::External)
        );
        let tagged: Vec<_> = entries
            .iter()
            .filter(|event| event.kind == EventKind::Vcs)
            .collect();
        assert_eq!(tagged.len(), 2);
        let entry = tagged[0];
        assert_eq!(entry.label.as_deref(), Some(label));
        assert_eq!(entry.path.as_deref(), Some(Path::new(path)));
        assert_eq!(
            store
                .content(entry.object.as_deref().unwrap(), entry.len)
                .unwrap(),
            before
        );
        let published = tagged[1];
        assert_eq!(published.group, entry.group);
        assert_eq!(published.label, entry.label);
        assert_eq!(published.path, entry.path);
        assert_eq!(
            store
                .content(published.object.as_deref().unwrap(), published.len)
                .unwrap(),
            after
        );
    }

    #[gpui::test]
    fn rollback_labels_its_preimage_and_suppresses_the_watcher_echo(cx: &mut TestAppContext) {
        let git = Fixture::new();
        git.commit_file("a.ts", "before\nold\nafter\n");
        let mut work = workbench(&git, cx, true);
        let before = b"before\nnew\nafter\n";
        let path = work.write("a.ts", before);
        work.open(&path);
        work.until("hunk marker did not appear", |work| {
            work.read(|view, _| {
                view.documents
                    .active()
                    .unwrap()
                    .changes
                    .hidden_in(1..2)
                    .next()
                    .is_some()
            })
        });
        work.update(|view, window, cx| {
            assert!(view.show_change_at_row(1, Some(Operation::Rollback), window, cx));
        });
        work.settle();
        work.keys("enter");
        let recorder = history(&work);
        let (release, waiting) = mpsc::channel();
        recorder.run(move |_, _| {
            let _ = waiting.recv_timeout(Duration::from_secs(15));
        });
        work.update(|view, _, cx| {
            assert!(view.respond_hunk_dialog(Choice::Rollback, cx));
        });
        drain_git(&mut work);
        assert_eq!(fs::read(&path).unwrap(), b"before\nold\nafter\n");

        // A newer revision can arrive before the asynchronous label job runs.
        seed(&recorder, "a.ts", b"later revision");
        release.send(()).unwrap();
        send_changes(&mut work, [("a.ts", ChangeKind::Changed)]);
        assert_vcs_images(
            &recorder,
            "Rollback Change",
            "a.ts",
            before,
            b"before\nold\nafter\n",
        );
    }

    #[gpui::test]
    fn conflict_resolution_stage_failure_leaves_no_write_receipt(cx: &mut TestAppContext) {
        let git = Fixture::new();
        git.commit_file(FILE, "base\n");
        git.git(&["switch", "-c", "topic"]);
        git.commit_file(FILE, "theirs\n");
        git.git(&["switch", "main"]);
        git.commit_file(FILE, "ours\n");
        assert!(tempest_git::fixture::git(&git.root, &["merge", "topic"]).is_err());
        fs::write(
            git.root.join(".git/info/attributes"),
            format!("{FILE} filter=fail\n"),
        )
        .unwrap();
        git.git(&["config", "filter.fail.clean", "false"]);
        git.git(&["config", "filter.fail.required", "true"]);
        let mut work = workbench(&git, cx, true);
        let path = git.root.join(FILE);
        let before = fs::read(&path).unwrap();
        work.open(&path);
        work.until("merge view did not open", |work| {
            work.read(|view, _| view.documents.active().unwrap().merge().is_some())
        });
        work.update(|view, _, cx| {
            view.choose_merge_chunk(0, ChunkChoice::Accept(PaneSide::Right), cx);
        });
        work.settle();
        work.click("merge-resolve");
        drain_git(&mut work);
        assert_eq!(fs::read(&path).unwrap(), before);
        assert!(!git.git(&["ls-files", "-u", "--", FILE]).is_empty());
        work.read(|view, _| {
            assert!(
                view.git
                    .state
                    .result_line
                    .as_deref()
                    .unwrap()
                    .contains("clean filter")
            );
        });
        let recorder = history(&work);
        send_changes(&mut work, [(FILE, ChangeKind::Changed)]);
        assert!(events(&recorder).is_empty());
        external_write(&path, b"theirs\n");
        send_changes(&mut work, [(FILE, ChangeKind::Changed)]);
        assert_eq!(
            snapshots(&recorder),
            [(EventKind::External, b"theirs\n".to_vec())],
            "the failed stage must not suppress a later genuine external write",
        );
    }

    #[gpui::test]
    fn conflict_resolution_labels_its_preimage_and_suppresses_the_watcher_echo(
        cx: &mut TestAppContext,
    ) {
        let git = Fixture::new();
        git.commit_file(FILE, "base\n");
        git.git(&["switch", "-c", "topic"]);
        git.commit_file(FILE, "theirs\n");
        git.git(&["switch", "main"]);
        git.commit_file(FILE, "ours\n");
        assert!(tempest_git::fixture::git(&git.root, &["merge", "topic"]).is_err());
        let mut work = workbench(&git, cx, true);
        let path = git.root.join(FILE);
        let before = fs::read(&path).unwrap();
        work.open(&path);
        work.until("merge view did not open", |work| {
            work.read(|view, _| view.documents.active().unwrap().merge().is_some())
        });
        work.update(|view, _, cx| {
            view.choose_merge_chunk(0, ChunkChoice::Accept(PaneSide::Right), cx);
        });
        work.settle();
        work.click("merge-resolve");
        drain_git(&mut work);
        assert_eq!(fs::read(&path).unwrap(), b"theirs\n");
        assert!(git.git(&["ls-files", "-u", "--", FILE]).is_empty());
        send_changes(&mut work, [(FILE, ChangeKind::Changed)]);
        assert_vcs_images(
            &history(&work),
            "Resolve Conflict",
            FILE,
            &before,
            b"theirs\n",
        );
    }
}

#[gpui::test]
fn restoring_from_folder_history_suppresses_its_watcher_echo(cx: &mut TestAppContext) {
    use crate::state::local_history::Scope;

    cx.executor().allow_parking();
    let (_temp, mut work) = fixture(cx);
    work.update(|view, _, cx| view.answer_folder_trust(false, cx));
    work.settle();
    let recorder = history(&work);
    let path = work.write(FILE, "before deletion");
    seed(&recorder, FILE, b"before deletion");
    fs::remove_file(&path).unwrap();
    send_changes(&mut work, [(FILE, ChangeKind::Removed)]);
    flush(&recorder);
    work.update(|view, window, cx| {
        view.open_local_history_tab(Scope::Folder("".into()), None, cx)
            .unwrap();
        view.focus_editor(window, cx);
    });
    work.settle();
    work.visual.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });
    work.click("history-disclosure-0");
    work.click("history-row-1");
    work.visual.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });
    work.click("history-restore-file");
    assert_eq!(fs::read(&path).unwrap(), b"before deletion");
    flush(&recorder);
    // A differing newest revision makes the watcher distinguish the write receipt
    // from its normal unchanged-content check.
    seed(&recorder, FILE, b"later captured text");
    send_changes(&mut work, [(FILE, ChangeKind::Changed)]);
    let events = events(&recorder);
    assert_eq!(
        events
            .iter()
            .filter(|event| event.kind == EventKind::Revert)
            .count(),
        1
    );
    assert!(events.iter().all(|event| event.kind != EventKind::External));
}

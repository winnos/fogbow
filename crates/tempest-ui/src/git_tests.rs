use std::{
    cell::Cell,
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::Command,
    rc::Rc,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use gpui::{Entity, TestAppContext};
use tempest_git::{Change, Entry, GitError, Progress, PushOptions, SyncError, discover};
use tempest_project::TrustStore;

use crate::{
    foundation::Foundation,
    git::GitSession,
    git_test_support::{Fixture, WAIT, WATCH_SETUP_TIMEOUT},
    state::{
        dialog::Choice,
        git::{Off, Repo},
        scenes::GitScene,
        theme::Appearance,
    },
    theme_adapter::ThemeAdapter,
};

const NATIVE_TIMEOUT: Duration = Duration::from_secs(30);

fn window(cx: &mut TestAppContext) -> Entity<Foundation> {
    cx.executor().allow_parking(); // Git and the filesystem watchers run on native threads.
    cx.update(|app| {
        gpui_component::init(app);
        app.set_global(ThemeAdapter::new(Appearance::Dark));
        app.bind_keys(crate::actions::key_bindings(app));
    });
    cx.add_window(Foundation::new).root(cx).unwrap()
}

pub(crate) fn mount(fixture: &Fixture, cx: &mut TestAppContext) -> Entity<Foundation> {
    let owner = window(cx);
    let git_dir = discover(&fixture.root).unwrap().git_dir;
    let started = GitSession::start(fixture.open(), &git_dir, &fixture.support, false).unwrap();
    owner.update(cx, |view, cx| view.install_git_session(started, cx));
    drain(&owner, cx);
    owner.read_with(cx, |view, _| {
        assert!(matches!(view.git.state.repo, Repo::Ready(_)))
    });
    owner
}

fn drain(owner: &Entity<Foundation>, cx: &mut TestAppContext) {
    owner.read_with(cx, |view, _| view.git.session.as_ref().unwrap().drain());
    cx.run_until_parked();
}

#[gpui::test]
fn writes_run_in_submission_order(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fs::write(fixture.root.join("file.txt"), "contents").unwrap();
    let owner = mount(&fixture, cx);
    let (send, results) = mpsc::channel();
    let staged = send.clone();
    owner.update(cx, |view, _| {
        assert!(view.git_write(
            "Stage",
            false,
            |repo, _, _| repo.stage(&[Path::new("file.txt")]),
            move |_, result, _| {
                result.unwrap();
                staged.send("staged").unwrap();
            },
        ));
        assert!(view.git_write(
            "Commit",
            false,
            |repo, _, _| repo.commit("First commit"),
            move |_, result, _| {
                result.unwrap();
                send.send("committed").unwrap();
            },
        ));
    });
    drain(&owner, cx);
    assert_eq!(
        results.try_iter().collect::<Vec<_>>(),
        ["staged", "committed"]
    );
    assert_eq!(fixture.git(&["log", "-1", "--format=%s"]), "First commit");
}

#[gpui::test]
fn a_read_started_before_a_write_is_dropped(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fs::write(fixture.root.join("file.txt"), "contents").unwrap();
    let owner = mount(&fixture, cx);
    let (read_started, reading) = mpsc::channel();
    let (write_finished, written) = mpsc::channel();
    let accepted = Rc::new(Cell::new(false));
    owner.update(cx, |view, cx| {
        let accepted = accepted.clone();
        view.git_read(
            move |repo| {
                let old = repo.status().unwrap();
                read_started.send(()).unwrap();
                written.recv_timeout(WAIT).unwrap();
                old
            },
            move |_, _, _| accepted.set(true),
            cx,
        );
        assert!(view.git_write(
            "Stage",
            false,
            move |repo, _, _| {
                reading.recv_timeout(WAIT).unwrap();
                repo.stage(&[Path::new("file.txt")])
            },
            |_, result, _| result.unwrap(),
        ));
        assert!(view.git_write(
            "Check the index",
            false,
            move |repo, _, _| {
                // The worker has published completion of the previous write.
                write_finished.send(()).unwrap();
                repo.status()
            },
            |_, result, _| {
                result.unwrap();
            },
        ));
    });
    cx.run_until_parked();
    drain(&owner, cx);
    assert!(!accepted.get());
    owner.update(cx, |view, cx| {
        let accepted = accepted.clone();
        view.git_read(
            |repo| repo.status(),
            move |_, status, _| {
                assert_eq!(status.unwrap().entries.len(), 1);
                accepted.set(true);
            },
            cx,
        );
    });
    cx.run_until_parked();
    assert!(accepted.get());
}

#[gpui::test]
fn status_is_refreshed_after_every_write(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fs::write(fixture.root.join("file.txt"), "contents").unwrap();
    let owner = mount(&fixture, cx);
    owner.update(cx, |view, _| {
        assert!(view.git_write(
            "Stage",
            false,
            |repo, _, _| repo.stage(&[Path::new("file.txt")]),
            |view, result, _| {
                result.unwrap();
                assert!(matches!(
                    view.git.state.entry_for(Path::new("file.txt")),
                    Some(Entry::Tracked {
                        index: Change::Added,
                        ..
                    })
                ));
            },
        ));
        assert!(view.git_write(
            "Commit",
            false,
            |repo, _, _| repo.commit("First commit"),
            |view, result, _| {
                result.unwrap();
                let Repo::Ready(ready) = &view.git.state.repo else {
                    panic!("repository is off")
                };
                assert!(ready.head.oid.is_some());
                assert!(ready.entries.is_empty());
            },
        ));
    });
    drain(&owner, cx);
}

#[gpui::test]
fn progress_reaches_state_and_notifies(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fs::write(fixture.root.join("file.txt"), "contents").unwrap();
    let owner = mount(&fixture, cx);
    let progress = Rc::new(Cell::new(None));
    let _observer = cx.update(|app| {
        let progress = progress.clone();
        app.observe(&owner, move |owner, app| {
            if let Some(activity) = &owner.read(app).git.state.activity
                && activity.percent.is_some()
            {
                progress.set(activity.percent);
            }
        })
    });
    let (reported, received) = mpsc::channel();
    let (resume, released) = mpsc::channel();
    owner.update(cx, |view, _| {
        assert!(view.git_write(
            "Stage",
            true,
            move |repo, publish, _| {
                for current in 0..=3 {
                    publish(Progress::Phase {
                        remote: "origin".into(),
                        phase: "Receiving objects".into(),
                        current,
                        total: Some(4),
                        done: false,
                    });
                }
                reported.send(()).unwrap();
                released.recv_timeout(WAIT).unwrap();
                repo.stage(&[Path::new("file.txt")])
            },
            |_, result, _| result.unwrap(),
        ));
    });
    received.recv_timeout(WAIT).unwrap();
    cx.run_until_parked();
    assert_eq!(progress.get(), Some(75));
    owner.read_with(cx, |view, _| {
        let activity = view.git.state.activity.as_ref().unwrap();
        assert_eq!(activity.remote.as_deref(), Some("origin"));
        assert_eq!(activity.phase.as_deref(), Some("Receiving objects"));
        assert!(activity.cancellable);
    });
    resume.send(()).unwrap();
    drain(&owner, cx);
}

#[gpui::test]
fn cancel_stops_a_held_push_to_a_file_remote(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.commit_file("file.txt", "initial");
    assert!(fixture.bare_remote().starts_with("file://"));
    let hook = fixture.sleeping_hook("pre-push");
    let owner = mount(&fixture, cx);
    let (send, received) = mpsc::channel();
    owner.update(cx, |view, _| {
        assert!(view.git_write(
            "Push",
            true,
            move |repo, progress, cancel| {
                repo.push(
                    &PushOptions {
                        remote: Some("origin".into()),
                        ..PushOptions::default()
                    },
                    progress,
                    cancel,
                )
            },
            move |_, result, _| send.send(result).unwrap(),
        ));
    });
    let mut socket = hook.wait_until_running();
    cx.run_until_parked();
    owner.read_with(cx, |view, _| view.cancel_git_write());
    assert_eq!(
        socket.read(&mut [0]).unwrap(),
        0,
        "hook survived cancellation"
    );
    drain(&owner, cx);
    assert!(matches!(
        received.try_recv().unwrap(),
        Err(SyncError::Cancelled)
    ));
    assert!(fixture.git(&["ls-remote", "origin"]).is_empty());
}

#[gpui::test]
fn dropping_the_session_never_blocks_the_main_thread_on_a_held_hook(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fs::write(fixture.root.join("file.txt"), "contents").unwrap();
    fixture.git(&["add", "--", "file.txt"]);
    let hook = fixture.sleeping_hook("pre-commit");
    let owner = mount(&fixture, cx);
    let (send, job_done) = mpsc::channel();
    owner.update(cx, |view, _| {
        assert!(view.git_write(
            "Commit",
            false,
            move |repo, _, _| {
                let result = repo.commit("Held");
                send.send(result.is_ok()).unwrap();
                result
            },
            |_, _, _| panic!("a dropped session delivered a completion"),
        ));
    });
    let socket = hook.wait_until_running();
    let window = cx.update(|app| app.windows()[0]);
    let mut visual = gpui::VisualTestContext::from_window(window, cx);
    visual.simulate_keystrokes("cmd-q");
    visual.run_until_parked();
    owner.read_with(&visual, |view, _| {
        assert_eq!(
            view.dialog.as_ref().map(|dialog| dialog.title.as_str()),
            Some("A Git operation is running"),
        );
        assert!(!view.quit_started);
    });
    let (release, wait) = mpsc::channel();
    let watchdog = thread::spawn(move || {
        let released = wait.recv_timeout(WAIT);
        drop(socket);
        released.is_ok()
    });
    owner.update(cx, |view, _| view.git = Default::default());
    let _ = release.send(());
    assert!(
        watchdog.join().unwrap(),
        "dropping the session waited for the hook"
    );
    assert!(job_done.recv_timeout(WAIT).unwrap());
    cx.run_until_parked();
}

#[gpui::test]
fn a_revoked_trust_turns_the_session_off(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let owner = mount(&fixture, cx);
    fs::write(fixture.support.join("trust.json"), "[]").unwrap();
    owner.read_with(cx, |view, _| view.request_git_status());
    drain(&owner, cx);
    owner.read_with(cx, |view, _| {
        assert_eq!(view.git.state.repo, Repo::Off(Off::Untrusted));
        assert!(view.git.session.is_none());
    });
}

#[gpui::test]
fn a_held_index_lock_reports_a_clear_message(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fs::write(fixture.root.join("file.txt"), "contents").unwrap();
    let owner = mount(&fixture, cx);
    let lock = fixture.root.join(".git/index.lock");
    fs::write(&lock, "").unwrap();
    owner.update(cx, |view, _| {
        assert!(view.git_write(
            "Stage",
            false,
            |repo, _, _| repo.stage(&[Path::new("file.txt")]),
            |_, result, _| assert!(matches!(result, Err(GitError::Failed { .. }))),
        ));
    });
    drain(&owner, cx);
    owner.read_with(cx, |view, _| {
        assert_eq!(
            view.git.state.result_line.as_deref(),
            Some("Another Git command is using the repository — try again"),
        );
        assert!(matches!(
            view.git.state.entry_for(Path::new("file.txt")),
            Some(Entry::Untracked { .. })
        ));
    });
    assert!(lock.is_file());
}

fn open_project(fixture: &Fixture, root: &Path, cx: &mut TestAppContext) -> Entity<Foundation> {
    open_project_with_watch(fixture, root, cx, false)
}

fn open_project_with_watch(
    fixture: &Fixture,
    root: &Path,
    cx: &mut TestAppContext,
    watch_native: bool,
) -> Entity<Foundation> {
    let owner = window(cx);
    owner.update(cx, |view, cx| {
        view.lsp_environment.path = fixture.path_env.clone();
        view.open_project(root.to_owned(), cx);
        view.begin_folder_trust(fixture.support.clone(), cx);
        view.git.watch_native = watch_native;
    });
    cx.run_until_parked();
    owner
}

fn await_ready(owner: &Entity<Foundation>, cx: &mut TestAppContext) {
    drain(owner, cx);
    owner.read_with(cx, |view, _| {
        assert!(matches!(view.git.state.repo, Repo::Ready(_)));
    });
}

fn await_worktree_watcher(owner: &Entity<Foundation>, cx: &mut TestAppContext) {
    owner.read_with(cx, |view, _| {
        let session = view.git.session.as_ref().expect("Git session");
        session
            .watch_ready
            .recv_timeout(WATCH_SETUP_TIMEOUT)
            .unwrap();
    });
    await_ready(owner, cx);
}

fn refresh(owner: &Entity<Foundation>, cx: &mut TestAppContext) {
    owner.read_with(cx, |view, _| view.request_git_status());
    drain(owner, cx);
}

fn await_native_refresh(
    owner: &Entity<Foundation>,
    cx: &mut TestAppContext,
    matches: impl Fn(&Foundation) -> bool,
) {
    let deadline = Instant::now() + NATIVE_TIMEOUT;
    while !owner.read_with(cx, |view, _| matches(view)) {
        owner.read_with(cx, |view, _| {
            view.git
                .session
                .as_ref()
                .unwrap()
                .snapshots
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap();
        });
        cx.run_until_parked();
    }
}

fn enclosing_fixture() -> (Fixture, PathBuf) {
    let fixture = Fixture::new();
    let app = fixture.root.join("packages/app");
    fs::create_dir_all(&app).unwrap();
    fixture.commit_file("packages/app/file.txt", "initial");
    fixture.trust(&app);
    (fixture, app)
}

#[gpui::test]
fn a_trusted_project_inside_a_repository_is_detected(cx: &mut TestAppContext) {
    let (fixture, app) = enclosing_fixture();
    fixture.trust(&fixture.root);
    let owner = open_project(&fixture, &app, cx);
    await_ready(&owner, cx);
    owner.read_with(cx, |view, _| {
        let Repo::Ready(ready) = &view.git.state.repo else {
            panic!("repository is off")
        };
        assert_eq!(ready.worktree, fixture.root);
        assert_eq!(ready.head.branch.as_deref(), Some("main"));
        assert!(ready.entries.is_empty());
        assert!(view.dialog.is_none());
    });
}

#[gpui::test]
fn an_untrusted_project_keeps_git_off(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let owner = open_project(&fixture, &fixture.root, cx);
    owner.update(cx, |view, cx| {
        assert!(view.trust_dialog_visible());
        assert!(view.git.session.is_none());
        view.respond_dialog(Choice::DontTrust, cx);
        assert_eq!(view.git.state.repo, Repo::Off(Off::Untrusted));
        assert!(view.git.session.is_none());
        assert!(view.dialog.is_none());
    });
}

#[gpui::test]
fn a_folder_without_a_repository_is_off(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let folder = fixture.root.with_file_name("loose");
    fs::create_dir(&folder).unwrap();
    fixture.trust(&folder);
    let owner = open_project(&fixture, &folder, cx);
    owner.read_with(cx, |view, _| {
        assert_eq!(view.git.state.repo, Repo::Off(Off::NoRepository));
        assert!(view.git.session.is_none());
        assert!(view.dialog.is_none());
    });
}

#[gpui::test]
fn an_enclosing_worktree_prompts_and_trust_is_persisted(cx: &mut TestAppContext) {
    let (fixture, app) = enclosing_fixture();
    let owner = open_project(&fixture, &app, cx);
    owner.update(cx, |view, cx| {
        assert_eq!(view.server_trust(), Some(true));
        assert_eq!(
            view.git.state.repo,
            Repo::Off(Off::UntrustedWorktree(fixture.root.clone()))
        );
        assert!(view.git_scene_ready(GitScene::WorktreeTrust));
        assert!(view.git.session.is_none());
        let root = fixture.root.to_str().unwrap();
        let dialog = view.dialog.as_ref().unwrap();
        assert_eq!(dialog.path.as_deref(), Some(root));
        assert!(
            dialog
                .body
                .contains(&format!("This also trusts {root} as a project folder"))
        );
        view.respond_dialog(Choice::TrustRepository, cx);
        assert!(view.dialog.as_ref().unwrap().busy);
    });
    cx.run_until_parked();
    await_ready(&owner, cx);
    assert!(TrustStore::load(&fixture.support).is_trusted(&fixture.root));
    owner.read_with(cx, |view, _| assert!(view.dialog.is_none()));
}

#[gpui::test]
fn trusting_the_repository_marks_its_root_trusted_as_a_folder(cx: &mut TestAppContext) {
    let (fixture, app) = enclosing_fixture();
    let owner = open_project(&fixture, &app, cx);
    owner.update(cx, |view, cx| {
        view.respond_dialog(Choice::TrustRepository, cx)
    });
    cx.run_until_parked();
    await_ready(&owner, cx);
    owner.update(cx, |view, cx| {
        view.open_project(fixture.root.clone(), cx);
        view.begin_folder_trust(fixture.support.clone(), cx);
    });
    cx.run_until_parked();
    await_ready(&owner, cx);
    owner.read_with(cx, |view, _| {
        assert_eq!(view.server_trust(), Some(true));
        assert!(view.dialog.is_none());
    });
}

#[gpui::test]
fn declining_the_worktree_prompt_keeps_git_off_and_persists_nothing(cx: &mut TestAppContext) {
    let (fixture, app) = enclosing_fixture();
    let original = fs::read(fixture.support.join("trust.json")).unwrap();
    let owner = open_project(&fixture, &app, cx);
    owner.update(cx, |view, cx| {
        assert!(view.git_scene_ready(GitScene::WorktreeTrust));
        view.respond_dialog(Choice::DontTrustRepository, cx);
        assert_eq!(
            view.git.state.repo,
            Repo::Off(Off::UntrustedWorktree(fixture.root.clone()))
        );
        assert!(view.git.session.is_none());
        assert!(view.dialog.is_none());
    });
    assert_eq!(
        fs::read(fixture.support.join("trust.json")).unwrap(),
        original
    );
}

#[gpui::test]
fn a_missing_git_binary_reports_git_not_found(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.trust(&fixture.root);
    let owner = window(cx);
    owner.update(cx, |view, cx| {
        view.lsp_environment.path.clear();
        view.open_project(fixture.root.clone(), cx);
        view.begin_folder_trust(fixture.support.clone(), cx);
    });
    cx.run_until_parked();
    owner.read_with(cx, |view, _| {
        assert_eq!(view.git.state.repo, Repo::Off(Off::GitNotFound));
        assert!(view.git.session.is_none());
    });
}

#[gpui::test]
fn switching_projects_drops_the_old_session(cx: &mut TestAppContext) {
    let first = Fixture::new();
    first.trust(&first.root);
    let owner = open_project(&first, &first.root, cx);
    await_ready(&owner, cx);
    let second = Fixture::new();
    let second_head = second.commit_file("second.txt", "initial");
    second.trust(&second.root);
    owner.update(cx, |view, cx| {
        view.open_project(second.root.clone(), cx);
        assert!(
            view.git.session.is_none(),
            "previous session survived attach"
        );
        view.lsp_environment.path = second.path_env.clone();
        view.begin_folder_trust(second.support.clone(), cx);
    });
    cx.run_until_parked();
    await_ready(&owner, cx);
    owner.read_with(cx, |view, _| {
        let Repo::Ready(ready) = &view.git.state.repo else {
            panic!("repository is off")
        };
        assert_eq!(ready.worktree, second.root);
        assert_eq!(ready.head.oid.as_deref(), Some(second_head.as_str()));
    });
}

#[gpui::test]
fn a_commit_made_outside_the_ide_refreshes_head(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let first_head = fixture.commit_file("file.txt", "before");
    fixture.trust(&fixture.root);
    let owner = open_project(&fixture, &fixture.root, cx);
    await_ready(&owner, cx);
    let next_head = fixture.commit_file("file.txt", "after");
    assert_ne!(first_head, next_head);
    refresh(&owner, cx);
    owner.read_with(cx, |view, _| {
        assert!(matches!(&view.git.state.repo, Repo::Ready(ready) if ready.head.oid.as_ref() == Some(&next_head)));
    });
}

#[gpui::test]
fn saving_a_file_lists_it_as_unstaged(cx: &mut TestAppContext) {
    use tempest_text::{Change as Edit, EditKind, SelectionSet, Transaction};
    let fixture = Fixture::new();
    fixture.commit_file("file.txt", "before");
    fixture.trust(&fixture.root);
    let owner = open_project(&fixture, &fixture.root, cx);
    await_worktree_watcher(&owner, cx);
    owner.update(cx, |view, cx| {
        view.open_document(fixture.root.join("file.txt"), cx)
    });
    cx.run_until_parked();
    owner.update(cx, |view, cx| {
        let id = view.documents.active.unwrap();
        view.documents
            .get_mut(id)
            .unwrap()
            .apply(
                &Transaction::new(
                    vec![Edit::new(0..6, "after")],
                    SelectionSet::caret(0),
                    SelectionSet::caret(5),
                ),
                EditKind::Isolated,
                std::time::Duration::ZERO,
            )
            .unwrap();
        view.save_document(id, cx);
    });
    cx.run_until_parked();
    drain(&owner, cx);
    assert_eq!(
        fs::read_to_string(fixture.root.join("file.txt")).unwrap(),
        "after"
    );
    owner.read_with(cx, |view, _| {
        assert!(matches!(
            view.git.state.entry_for(Path::new("file.txt")),
            Some(Entry::Tracked {
                index: Change::Unmodified,
                worktree: Change::Modified,
                ..
            })
        ));
    });
}

#[gpui::test]
#[ignore = "waits for real FSEvents delivery, which has no latency bound on a loaded host; run scripts/test-native-watch.sh"]
fn a_file_created_in_the_dock_terminal_appears_as_unversioned(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.trust(&fixture.root);
    let owner = open_project_with_watch(&fixture, &fixture.root, cx, true);
    await_worktree_watcher(&owner, cx);
    // The dock's shell reaches the Git session through these same filesystem events.
    assert!(
        Command::new("/bin/sh")
            .args(["-c", "printf '%s\\n' contents > terminal.txt"])
            .current_dir(&fixture.root)
            .status()
            .unwrap()
            .success()
    );
    await_native_refresh(&owner, cx, |view| {
        matches!(
            view.git.state.entry_for(Path::new("terminal.txt")),
            Some(Entry::Untracked { .. })
        )
    });
}

mod git_markers {
    use super::*;
    use crate::state::git_markers::{ChangeKind, Marker};
    use std::time::Duration;
    use tempest_text::{Change as Edit, EditKind, SelectionSet, Transaction};

    fn open_tracked(fixture: &Fixture, name: &str, cx: &mut TestAppContext) -> Entity<Foundation> {
        let owner = mount(fixture, cx);
        owner.update(cx, |view, cx| {
            view.open_document(fixture.root.join(name), cx)
        });
        cx.run_until_parked();
        owner
    }

    fn edit(owner: &Entity<Foundation>, cx: &mut TestAppContext, start: usize, end: usize) {
        owner.update(cx, |view, cx| {
            let before = view.documents.active().unwrap().selections.clone();
            view.apply_editor_transaction(
                Transaction::new(
                    vec![Edit::new(start..end, "new")],
                    before,
                    SelectionSet::caret(start + 3),
                ),
                EditKind::Typing,
                cx,
            );
        });
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(120));
        cx.run_until_parked();
    }

    #[gpui::test]
    fn typing_in_a_tracked_file_produces_markers_without_saving(cx: &mut TestAppContext) {
        let fixture = Fixture::new();
        fixture.commit_file("file.txt", "same\nold\nlast\n");
        let owner = open_tracked(&fixture, "file.txt", cx);
        edit(&owner, cx, 5, 8);
        owner.read_with(cx, |view, _| {
            let doc = view.documents.active().unwrap();
            assert!(doc.dirty);
            assert_eq!(
                doc.changes.rows(),
                [Marker {
                    rows: 1..2,
                    kind: ChangeKind::Modified,
                    staged: false
                }]
            );
        });
        assert_eq!(
            fs::read(fixture.root.join("file.txt")).unwrap(),
            b"same\nold\nlast\n"
        );
    }

    #[gpui::test]
    fn markers_follow_a_commit_made_outside_the_ide(cx: &mut TestAppContext) {
        let fixture = Fixture::new();
        fixture.commit_file("file.txt", "old\n");
        let owner = open_tracked(&fixture, "file.txt", cx);
        edit(&owner, cx, 0, 3);
        owner.read_with(cx, |view, _| {
            assert!(!view.documents.active().unwrap().changes.rows().is_empty());
        });
        let head = fixture.commit_file("file.txt", "new\n");
        refresh(&owner, cx);
        owner.read_with(cx, |view, _| {
            assert!(matches!(&view.git.state.repo, Repo::Ready(ready) if ready.head.oid.as_ref() == Some(&head)));
            let doc = view.documents.active().unwrap();
            assert!(doc.changes.tracked());
            assert!(doc.changes.rows().is_empty());
        });
    }

    #[gpui::test]
    fn a_crlf_file_with_one_edit_has_one_marker(cx: &mut TestAppContext) {
        let fixture = Fixture::new();
        fixture.git(&["config", "core.autocrlf", "false"]);
        fixture.commit_file("file.txt", "same\r\nold\r\nlast");
        let owner = open_tracked(&fixture, "file.txt", cx);
        edit(&owner, cx, 5, 8);
        owner.read_with(cx, |view, _| {
            let doc = view.documents.active().unwrap();
            assert_eq!(
                doc.buffer.as_ref().unwrap().serialize(),
                "same\r\nnew\r\nlast"
            );
            assert_eq!(
                doc.changes.rows(),
                [Marker {
                    rows: 1..2,
                    kind: ChangeKind::Modified,
                    staged: false
                }]
            );
        });
    }

    #[gpui::test]
    fn a_filtered_file_shows_the_notice_instead_of_markers(cx: &mut TestAppContext) {
        let fixture = Fixture::new();
        fixture.commit_file(".gitattributes", "file.txt filter=example\n");
        fixture.commit_file("file.txt", "old\n");
        fs::write(fixture.root.join("file.txt"), "new\n").unwrap();
        let owner = open_tracked(&fixture, "file.txt", cx);
        owner.read_with(cx, |view, _| {
            assert_eq!(
                view.dialog.as_ref().unwrap().title,
                "Changes unavailable for filtered files"
            );
            assert!(view.documents.active().unwrap().changes.rows().is_empty());
        });
    }
}

#[gpui::test]
fn close_project_waits_for_a_held_git_write_to_exit(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.commit_file("file.txt", "initial");
    fixture.bare_remote();
    let hook = fixture.sleeping_hook("pre-push");
    let owner = window(cx);
    cx.update(|app| {
        crate::project_switch::install(fixture.support.clone(), &fixture.root, |_| {}, app);
    });
    owner.update(cx, |view, cx| {
        view.open_project(fixture.root.clone(), cx);
        let git_dir = discover(&fixture.root).unwrap().git_dir;
        let session = GitSession::start(fixture.open(), &git_dir, &fixture.support, false).unwrap();
        view.install_git_session(session, cx);
    });
    let (send, exited) = mpsc::channel();
    owner.update(cx, |view, _| {
        assert!(view.git_write(
            "Push",
            true,
            move |repo, progress, cancel| {
                let result = repo.push(
                    &PushOptions {
                        remote: Some("origin".into()),
                        ..PushOptions::default()
                    },
                    progress,
                    cancel,
                );
                let _ = send.send(matches!(result, Err(SyncError::Cancelled)));
                result
            },
            |_, _, _| {},
        ));
    });
    let mut socket = hook.wait_until_running();
    let window = cx.update(|app| app.windows()[0]);
    let mut visual = gpui::VisualTestContext::from_window(window, cx);
    visual.update(|window, app| {
        owner.update(app, |view, cx| view.request_close_project(window, cx));
    });
    crate::git_test_support::wait_for_welcome(&mut visual);
    assert_eq!(exited.try_recv(), Ok(true));
    assert_eq!(socket.read(&mut [0]).unwrap(), 0, "the Git hook survived");
}

#[gpui::test]
fn a_cancelled_read_is_not_adopted(cx: &mut TestAppContext) {
    use crate::git::ReadOutcome;

    let fixture = Fixture::new();
    let owner = mount(&fixture, cx);
    let (report, outcome) = mpsc::channel();
    owner.update(cx, |view, cx| {
        let cancel = view
            .git_read_cancellable(
                |repo, cancel| {
                    repo.log_filtered(
                        &tempest_git::LogQuery {
                            refs: tempest_git::LogRefs::Head,
                            limit: 10,
                        },
                        &tempest_git::LogFilter::default(),
                        cancel,
                    )
                },
                move |_, result, _| report.send(result).unwrap(),
                cx,
            )
            .unwrap();
        cancel.cancel();
    });
    cx.run_until_parked();
    assert!(matches!(
        outcome.try_recv().unwrap(),
        ReadOutcome::Cancelled
    ));
}

#[gpui::test]
fn a_cancellable_read_invalidated_by_a_write_reports_dropped(cx: &mut TestAppContext) {
    use crate::git::ReadOutcome;

    let fixture = Fixture::new();
    fs::write(fixture.root.join("file.txt"), "contents").unwrap();
    let owner = mount(&fixture, cx);
    let (started, reading) = mpsc::channel();
    let (finished, written) = mpsc::channel();
    let (report, outcome) = mpsc::channel();
    owner.update(cx, |view, cx| {
        view.git_read_cancellable(
            move |repo, _| {
                let status = repo.status().unwrap();
                started.send(()).unwrap();
                written.recv_timeout(WAIT).unwrap();
                status
            },
            move |_, result, _| report.send(result).unwrap(),
            cx,
        )
        .unwrap();
        assert!(view.git_write(
            "Stage",
            false,
            move |repo, _, _| {
                reading.recv_timeout(WAIT).unwrap();
                repo.stage(&[Path::new("file.txt")])
            },
            |_, result, _| result.unwrap(),
        ));
        assert!(view.git_write(
            "Check the index",
            false,
            move |repo, _, _| {
                // The worker's write epoch advanced before this command started.
                finished.send(()).unwrap();
                repo.status()
            },
            |_, result, _| {
                result.unwrap();
            },
        ));
    });
    cx.run_until_parked();
    drain(&owner, cx);
    assert!(matches!(outcome.try_recv().unwrap(), ReadOutcome::Dropped));

    let (report, outcome) = mpsc::channel();
    owner.update(cx, |view, cx| {
        view.git_read_cancellable(
            |repo, _| repo.status().unwrap().entries.len(),
            move |_, result, _| report.send(result).unwrap(),
            cx,
        )
        .unwrap();
    });
    cx.run_until_parked();
    assert_eq!(outcome.try_recv().unwrap(), ReadOutcome::Done(1));
}

#[gpui::test]
fn dropping_the_session_cancels_registered_reads(cx: &mut TestAppContext) {
    use crate::git::ReadOutcome;

    let fixture = Fixture::new();
    let owner = mount(&fixture, cx);
    let (report, outcomes) = mpsc::channel();
    owner.update(cx, |view, cx| {
        let handles = [report.clone(), report].map(|report| {
            view.git_read_cancellable(
                |_, cancel| assert!(cancel.is_cancelled()),
                move |_, result, _| report.send(result).unwrap(),
                cx,
            )
            .unwrap()
        });
        drop(view.git.session.take());
        assert!(handles.iter().all(tempest_git::Cancel::is_cancelled));
    });
    cx.run_until_parked();
    assert_eq!(
        outcomes.try_iter().collect::<Vec<_>>(),
        [ReadOutcome::Cancelled, ReadOutcome::Cancelled]
    );
}

#[gpui::test]
fn shutdown_waits_for_in_flight_reads(cx: &mut TestAppContext) {
    use futures::{FutureExt, future::BoxFuture};

    let fixture = Fixture::new();
    let owner = mount(&fixture, cx);
    let (send_shutdown, shutdown) = mpsc::channel::<BoxFuture<'static, ()>>();
    let (return_shutdown, reaped) = mpsc::channel();
    let (worker, exit) = owner.update(cx, |view, cx| {
        let worker = view.git.session.as_ref().unwrap().worker_exit();
        view.git_read_cancellable(
            move |_, cancel| {
                assert!(cancel.is_cancelled());
                let mut exit = shutdown.recv_timeout(WAIT).unwrap();
                assert!(
                    exit.as_mut().now_or_never().is_none(),
                    "shutdown completed before the read returned"
                );
                return_shutdown.send(exit).unwrap();
            },
            |_, _, _| {},
            cx,
        )
        .unwrap();
        (worker, view.shutdown_git().unwrap())
    });
    // The write worker cannot be the reason that shutdown is still pending.
    futures::executor::block_on(worker).unwrap();
    send_shutdown.send(exit).unwrap();
    cx.run_until_parked();
    let exit = reaped.try_recv().unwrap();
    assert_eq!(exit.now_or_never(), Some(()));
}

#[gpui::test]
fn shutdown_reaps_a_status_snapshot_held_in_fsmonitor(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.commit_file("file.txt", "initial");
    let owner = mount(&fixture, cx);
    let hook = fixture.sleeping_hook("fsmonitor");
    fixture.git(&["config", "core.fsmonitor", ".git/hooks/fsmonitor"]);
    owner.read_with(cx, |view, _| view.request_git_status());
    let socket = hook.wait_until_running();
    let exit = owner.update(cx, |view, _| view.shutdown_git().unwrap());
    futures::executor::block_on(exit);
    crate::git_test_support::assert_hook_stopped(socket, "Git shutdown");
}

#[gpui::test]
fn shutdown_waits_for_sigkill_when_a_git_write_ignores_sigterm(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.commit_file("file.txt", "initial");
    fs::write(fixture.root.join("file.txt"), "changed").unwrap();
    let owner = mount(&fixture, cx);
    let hook = fixture.sleeping_hook_ignoring_term("reference-transaction");
    owner.update(cx, |view, _| {
        assert!(view.git_write(
            "Creating stash…",
            true,
            |repo, _, cancel| repo.stash_push_cancellable("test", Default::default(), cancel),
            |_, _, _| {},
        ));
    });
    let mut socket = hook.wait_until_running();
    let (worker, exit) = owner.update(cx, |view, _| {
        let worker = view.git.session.as_ref().unwrap().worker_exit();
        (worker, view.shutdown_git().unwrap())
    });
    futures::executor::block_on(exit);
    use futures::FutureExt as _;
    assert_eq!(worker.now_or_never(), Some(Ok(())), "worker still reaping");
    assert_eq!(socket.read(&mut [0]).unwrap(), 0, "the Git hook survived");
}

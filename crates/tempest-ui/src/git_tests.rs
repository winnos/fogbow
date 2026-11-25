use std::{cell::Cell, fs, io::Read, path::Path, rc::Rc, sync::mpsc, thread};

use gpui::{Entity, TestAppContext};
use tempest_git::{Change, Entry, GitError, Progress, PushOptions, SyncError, discover};

use crate::{
    foundation::Foundation,
    git::GitSession,
    git_test_support::{Fixture, WAIT},
    state::{
        git::{Off, Repo},
        theme::Appearance,
    },
    theme_adapter::ThemeAdapter,
};

fn window(cx: &mut TestAppContext) -> Entity<Foundation> {
    cx.executor().allow_parking(); // Git and the filesystem watchers run on native threads.
    cx.update(|app| {
        gpui_component::init(app);
        app.set_global(ThemeAdapter::new(Appearance::Dark));
        app.bind_keys(crate::actions::key_bindings(app));
    });
    cx.add_window(Foundation::new).root(cx).unwrap()
}

fn mount(fixture: &Fixture, cx: &mut TestAppContext) -> Entity<Foundation> {
    let owner = window(cx);
    let git_dir = discover(&fixture.root).unwrap().git_dir;
    let started = GitSession::start(fixture.open(), &git_dir, &fixture.support).unwrap();
    owner.update(cx, |view, cx| view.install_git_session(started, cx));
    owner.read_with(cx, |view, _| {
        let session = view.git.session.as_ref().unwrap();
        session.watch_ready.recv_timeout(WAIT).unwrap();
    });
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

use std::{
    fs,
    io::{BufRead, BufReader},
    os::unix::{fs::PermissionsExt, net::UnixListener},
    path::{Path, PathBuf},
    sync::mpsc,
    time::{Duration, Instant},
};

use gpui::{
    App, AppContext as _, ClipboardItem, Context, Entity, EntityInputHandler, Modifiers,
    MouseButton, MouseDownEvent, MouseUpEvent, TestAppContext, VisualTestContext, Window,
};
use gpui_component::Root;
use tempest_git::{DiffTarget, Entry, GitError, Sequence, discover};

use crate::{
    actions,
    commit_panel::Focus,
    foundation::Foundation,
    git::GitSession,
    git_gutter_tests::click,
    git_test_support::{Fixture, WAIT, WATCH_SETUP_TIMEOUT},
    project_switch,
    state::{
        commit::Group, diff_view::RowKind, dock::ToolWindowId, focus::FocusRegion,
        git_view::DiffBase, scenes::GitScene, theme::Appearance,
    },
    terminal::Environment,
    theme_adapter::{ThemeAdapter, length, register_fonts},
};

const FILE: &str = "file.txt";

struct Workbench {
    owner: Entity<Foundation>,
    visual: VisualTestContext,
    fixture: Fixture,
}

impl Workbench {
    fn new(
        cx: &mut TestAppContext,
        fixture: Fixture,
        appearance: Appearance,
        repo: bool,
        watch_native: bool,
    ) -> Self {
        cx.executor().allow_parking();
        cx.update(|app| {
            gpui_component::init(app);
            register_fonts(app);
            app.set_global(ThemeAdapter::new(appearance));
            app.bind_keys(actions::key_bindings(app));
            project_switch::install(fixture.support.clone(), &fixture.root, |_| {}, app);
        });
        let window = cx.add_window(|window, cx| {
            let owner = cx.new(|cx| {
                let mut view = Foundation::new(window, cx);
                view.lsp_environment.path = fixture.path_env.clone();
                view.open_project(fixture.root.clone(), cx);
                view
            });
            Root::new(owner, window, cx)
        });
        let owner = window.root(cx).unwrap().read_with(cx, |root, _| {
            root.view().clone().downcast::<Foundation>().unwrap()
        });
        let visual = VisualTestContext::from_window(window.into(), cx);
        let mut work = Self {
            owner,
            visual,
            fixture,
        };
        if repo {
            let git_dir = discover(&work.fixture.root).unwrap().git_dir;
            let started = GitSession::start(
                work.fixture.open(),
                &git_dir,
                &work.fixture.support,
                watch_native,
            )
            .unwrap();
            work.update(|view, _, cx| view.install_git_session(started, cx));
            work.read(|view, _| {
                view.git
                    .session
                    .as_ref()
                    .unwrap()
                    .watch_ready
                    .recv_timeout(WATCH_SETUP_TIMEOUT)
                    .unwrap()
            });
            work.drain();
        }
        work
    }

    fn open(cx: &mut TestAppContext, fixture: Fixture) -> Self {
        Self::open_themed(cx, fixture, Appearance::Dark, false)
    }

    fn open_themed(
        cx: &mut TestAppContext,
        fixture: Fixture,
        appearance: Appearance,
        watch_native: bool,
    ) -> Self {
        let mut work = Self::new(cx, fixture, appearance, true, watch_native);
        work.keys("cmd-k");
        work.drain();
        work
    }

    fn read<T>(&self, read: impl FnOnce(&Foundation, &App) -> T) -> T {
        self.owner.read_with(&self.visual, read)
    }

    fn update(
        &mut self,
        update: impl FnOnce(&mut Foundation, &mut Window, &mut Context<Foundation>),
    ) {
        self.visual
            .update(|window, cx| self.owner.update(cx, |view, cx| update(view, window, cx)));
        self.visual.run_until_parked();
    }

    fn drain(&mut self) {
        self.read(|view, _| view.git.session.as_ref().unwrap().drain());
        self.visual.run_until_parked();
    }

    fn click(&mut self, selector: &'static str) {
        let point = self
            .visual
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("missing {selector}"))
            .center();
        click(&mut self.visual, point);
        self.visual.run_until_parked();
    }

    fn keys(&mut self, keys: &str) {
        self.visual.simulate_keystrokes(keys);
        self.visual.run_until_parked();
    }

    fn select_file(&mut self, group: Group, path: &str) {
        let index = self.row(group, path);
        self.click(selector("commit-file", index));
    }

    fn open_diff(&mut self, group: Group, path: &str) {
        let index = self.row(group, path);
        let position = self
            .visual
            .debug_bounds(selector("commit-file", index))
            .unwrap()
            .center();
        self.visual.simulate_event(MouseDownEvent {
            button: MouseButton::Left,
            position,
            modifiers: Modifiers::default(),
            click_count: 2,
            first_mouse: false,
        });
        self.visual.simulate_event(MouseUpEvent {
            button: MouseButton::Left,
            position,
            modifiers: Modifiers::default(),
            click_count: 2,
        });
        self.visual.run_until_parked();
    }

    fn diff_base(&self) -> DiffBase {
        self.read(|view, _| view.documents.active().unwrap().diff().unwrap().base)
    }

    fn paste(&mut self, text: &str) {
        self.visual
            .update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.into())));
        self.keys("cmd-v");
    }

    fn message(&mut self, text: &str) {
        self.click("commit-message");
        self.keys("cmd-a");
        if text.is_empty() {
            self.keys("backspace");
        } else {
            self.paste(text);
        }
    }

    fn mark(&mut self) {
        self.update(|view, window, cx| {
            view.replace_and_mark_text_in_range(None, "tiếng", None, window, cx);
            let range = view.marked_text_range(window, cx).unwrap();
            assert_eq!(range.end - range.start, "tiếng".encode_utf16().count());
        });
    }

    fn text(&self) -> String {
        self.read(|view, _| {
            view.commit
                .model
                .as_ref()
                .unwrap()
                .message
                .buffer
                .serialize()
        })
    }

    fn row(&self, group: Group, path: &str) -> usize {
        self.read(|view, _| {
            view.commit
                .model
                .as_ref()
                .unwrap()
                .rows
                .iter()
                .position(|row| row.group == group && row.path == Path::new(path))
                .expect("missing change")
        })
    }

    fn checkbox(&mut self, group: Group, file: &str) {
        let index = self.row(group, file);
        self.click(selector("commit-file-checkbox", index));
        self.drain();
    }

    fn hook(&self, name: &str, message: &str) {
        let path = self.fixture.root.join(".git/hooks").join(name);
        fs::write(
            &path,
            format!("#!/bin/sh\nprintf '%s\\n' '{message}' >&2\nexit 1\n"),
        )
        .unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn terminal(&mut self, script: &str, argument: PathBuf) {
        self.update(|view, _, _| {
            view.terminal_environment = Environment {
                shell: "/bin/sh".into(),
                args: vec![
                    "-c".into(),
                    script.into(),
                    "commit-panel-test".into(),
                    argument.into(),
                ],
                ..Environment::from_app(|_| None, None)
            };
        });
        self.keys("alt-f12");
        self.read(|view, cx| {
            assert_eq!(view.terminal.as_ref().unwrap().read(cx).sessions.len(), 1);
        });
    }
}

fn changed() -> Fixture {
    let fixture = Fixture::new();
    fixture.commit_file(FILE, "before\n");
    fs::write(fixture.root.join(FILE), "after\n").unwrap();
    fixture
}

fn selector(prefix: &str, index: usize) -> &'static str {
    Box::leak(format!("{prefix}-{index}").into_boxed_str())
}

fn staged() -> Fixture {
    let fixture = changed();
    fixture.git(&["add", "--", FILE]);
    fixture
}

#[gpui::test]
fn cmd_k_opens_and_focuses_the_commit_tab(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx, changed(), Appearance::Dark, true, false);
    fs::write(work.fixture.root.join("from-disk.txt"), "new").unwrap();
    work.keys("cmd-k");
    work.drain();
    work.read(|view, _| {
        assert!(view.dock.showing(ToolWindowId::Commit));
        assert!(view.dock_focused());
    });
    assert!(work.visual.debug_bounds("commit-panel").is_some());
    work.row(Group::Unversioned, "from-disk.txt");
}

#[gpui::test]
fn files_are_grouped(cx: &mut TestAppContext) {
    let fixture = staged();
    fs::write(fixture.root.join(FILE), "after\nalso unstaged\n").unwrap();
    fs::write(fixture.root.join("notes.txt"), "new\n").unwrap();
    let mut work = Workbench::open(cx, fixture);
    assert_eq!(work.row(Group::Staged, FILE), 0);
    assert_eq!(work.row(Group::Unstaged, FILE), 1);
    assert_eq!(work.row(Group::Unversioned, "notes.txt"), 2);
    let list = work.visual.debug_bounds("commit-files").unwrap();
    let notes = work.visual.debug_bounds("commit-file-2").unwrap();
    assert!(
        notes.bottom() < list.bottom(),
        "unversioned row is clipped: {notes:?} in {list:?}"
    );
    let border = work.read(|_, cx| length(cx.global::<ThemeAdapter>().scales.border.hairline));
    assert_eq!(notes.left(), list.left() + border);
    assert_eq!(notes.right(), list.right() - border);
}

#[gpui::test]
fn a_checkbox_stages_and_unstages_a_file(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, changed());
    work.checkbox(Group::Unstaged, FILE);
    assert_eq!(work.fixture.git(&["show", ":file.txt"]), "after");
    work.checkbox(Group::Staged, FILE);
    assert_eq!(work.fixture.git(&["show", ":file.txt"]), "before");
    work.row(Group::Unstaged, FILE);
}

#[gpui::test]
fn a_checked_unversioned_file_is_added(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fs::write(fixture.root.join(FILE), "new\n").unwrap();
    let mut work = Workbench::open(cx, fixture);
    work.checkbox(Group::Unversioned, FILE);
    assert_eq!(work.fixture.git(&["show", ":file.txt"]), "new");
    work.row(Group::Staged, FILE);
}

#[gpui::test]
fn a_partly_staged_file_shows_an_indeterminate_box(cx: &mut TestAppContext) {
    let fixture = staged();
    fs::write(fixture.root.join(FILE), "after\nplus more\n").unwrap();
    let mut work = Workbench::open(cx, fixture);
    work.row(Group::Staged, FILE);
    let index = work.row(Group::Unstaged, FILE);
    assert!(
        work.visual
            .debug_bounds(selector("commit-file-partial", index))
            .is_some()
    );
}

#[gpui::test]
fn the_message_field_marks_telex_text(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, staged());
    work.message("");
    work.mark();
    assert_eq!(work.text(), "");
    work.read(|view, _| assert_eq!(view.text_target().unwrap().text(), "tiếng"));
}

#[gpui::test]
fn enter_inserts_a_newline(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, staged());
    work.message("subject");
    work.keys("enter");
    work.visual.simulate_input("body");
    assert_eq!(work.text(), "subject\nbody");
}

#[gpui::test]
fn enter_while_composing_commits_the_mark_without_a_newline_or_a_commit(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, staged());
    work.message("");
    work.mark();
    work.keys("enter");
    assert_eq!(work.text(), "tiếng");
    assert_eq!(
        work.fixture.open().head_message().unwrap().unwrap().trim(),
        FILE
    );
}

#[gpui::test]
fn cmd_enter_while_composing_commits_the_mark_and_does_not_commit(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, staged());
    work.message("subject ");
    work.mark();
    work.keys("cmd-enter");
    work.drain();
    assert_eq!(work.text(), "subject tiếng");
    assert_eq!(
        work.fixture.open().head_message().unwrap().unwrap().trim(),
        FILE
    );
}

#[gpui::test]
fn cmd_enter_commits(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, staged());
    work.message("subject\n\nbody");
    work.keys("cmd-enter");
    work.drain();
    assert_eq!(
        work.fixture.open().head_message().unwrap().unwrap().trim(),
        "subject\n\nbody"
    );
    assert_eq!(work.text(), "");
}

#[gpui::test]
fn escape_while_composing_in_the_message_keeps_focus_and_drops_only_the_mark(
    cx: &mut TestAppContext,
) {
    let mut work = Workbench::open(cx, staged());
    work.message("subject ");
    work.mark();
    work.keys("escape");
    work.read(|view, _| {
        assert!(view.commit_message_focused());
        assert!(view.text_target().unwrap().composition().is_none());
    });
    assert_eq!(work.text(), "subject ");
    work.keys("escape");
    work.read(|view, _| assert!(view.focus.owns(FocusRegion::Editor)));
}

#[gpui::test]
fn tab_while_composing_in_the_message_commits_the_mark_first(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, staged());
    work.message("");
    work.mark();
    work.keys("tab");
    assert_eq!(work.text(), "tiếng");
    work.read(|view, _| assert!(view.commit_message_focused()));
    work.keys("tab");
    work.read(|view, _| assert!(view.commit.focus == Focus::Buttons));
}

#[gpui::test]
fn the_candidate_window_sits_under_the_composing_row_on_line_two(cx: &mut TestAppContext) {
    let mut work = Workbench::open_themed(cx, staged(), Appearance::Light, false);
    work.message("Tiêu đề\n");
    work.mark();
    work.update(|view, window, cx| {
        let range = view.marked_text_range(window, cx).unwrap();
        assert_eq!(range.start, "Tiêu đề\n".encode_utf16().count());
        let bounds = view.input.line_bounds.unwrap();
        let line = length(cx.global::<ThemeAdapter>().scales.typography.ui_md.line);
        let candidate = view.bounds_for_range(range, bounds, window, cx).unwrap();
        assert_eq!(candidate.origin.y, bounds.origin.y + line);
        assert!(candidate.size.width > gpui::Pixels::ZERO);
    });
}

#[gpui::test]
fn paste_keeps_newlines(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, staged());
    work.message("one\r\ntwo\nthree");
    assert_eq!(work.text(), "one\ntwo\nthree");
}

#[gpui::test]
fn copy_cut_paste_and_undo_work_with_dock_focus(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, staged());
    work.message("first\nsecond");
    work.keys("cmd-a cmd-c");
    work.visual.update(|_, cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().unwrap(),
            "first\nsecond"
        )
    });
    work.keys("cmd-x");
    assert_eq!(work.text(), "");
    work.keys("cmd-v");
    assert_eq!(work.text(), "first\nsecond");
    work.keys("cmd-z");
    assert_eq!(work.text(), "");
    work.keys("cmd-shift-z");
    assert_eq!(work.text(), "first\nsecond");
}

#[gpui::test]
fn cmd_v_in_the_message_with_a_live_terminal_session_pastes_into_the_message_only(
    cx: &mut TestAppContext,
) {
    let mut work = Workbench::open(cx, staged());
    let socket = work.fixture.root.with_file_name("paste.sock");
    let receiver = UnixListener::bind(&socket).unwrap();
    work.terminal(
        "stty -echo; { printf 'ready\\n'; /bin/cat; } | /usr/bin/nc -U \"$1\"",
        socket,
    );
    let mut poll = libc::pollfd {
        fd: std::os::fd::AsRawFd::as_raw_fd(&receiver),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: the listener is live and poll receives one initialized descriptor.
    assert_eq!(
        unsafe { libc::poll(&mut poll, 1, WAIT.as_millis() as i32) },
        1
    );
    let (stream, _) = receiver.accept().unwrap();
    stream.set_read_timeout(Some(WAIT)).unwrap();
    let mut connection = BufReader::new(stream);
    let mut line = String::new();
    connection.read_line(&mut line).unwrap();
    assert_eq!(line, "ready\n");
    work.click("dock-tab-commit");
    work.message("message-only");
    assert_eq!(work.text(), "message-only");
    work.read(|view, cx| {
        assert_eq!(view.terminal.as_ref().unwrap().read(cx).sessions.len(), 1);
        assert!(view.commit_message_focused());
    });
    // Send a control line through the same PTY. It will carry any leaked bytes.
    work.click("dock-tab-terminal");
    work.paste("terminal-only");
    work.keys("enter");
    line.clear();
    connection.read_line(&mut line).unwrap();
    assert_eq!(line, "terminal-only\n");
}

#[gpui::test]
fn commit_creates_a_commit_and_clears_the_message(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, staged());
    work.message("Update file");
    work.click("commit-submit");
    work.drain();
    assert_eq!(work.fixture.git(&["show", "HEAD:file.txt"]), "after");
    assert_eq!(
        work.fixture.open().head_message().unwrap().unwrap().trim(),
        "Update file"
    );
    assert_eq!(work.text(), "");
}

#[gpui::test]
fn commit_is_disabled_without_a_message_or_staged_files(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, changed());
    let head = work.fixture.git(&["rev-parse", "HEAD"]);
    work.message("A message");
    work.click("commit-submit");
    work.drain();
    assert_eq!(work.fixture.git(&["rev-parse", "HEAD"]), head);
    work.checkbox(Group::Unstaged, FILE);
    work.message("");
    work.click("commit-submit");
    work.drain();
    assert_eq!(work.fixture.git(&["rev-parse", "HEAD"]), head);
    assert!(work.visual.debug_bounds("commit-error").is_none());
}

#[gpui::test]
fn amend_loads_the_last_message_and_rewrites_the_commit(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, changed());
    work.click("commit-amend");
    assert_eq!(work.text(), "file.txt\n");
    work.message("Reworded subject");
    work.click("commit-submit");
    work.drain();
    assert_eq!(work.fixture.git(&["rev-list", "--count", "HEAD"]), "1");
    assert_eq!(
        work.fixture.open().head_message().unwrap().unwrap().trim(),
        "Reworded subject"
    );
    work.read(|view, _| assert!(!view.commit.model.as_ref().unwrap().amend));
}

#[gpui::test]
fn turning_amend_off_restores_the_draft(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, staged());
    work.message("draft");
    work.click("commit-amend");
    assert_eq!(work.text(), "file.txt\n");
    work.click("commit-amend");
    assert_eq!(work.text(), "draft");
}

#[gpui::test]
fn commit_and_push_pushes_after_the_commit(cx: &mut TestAppContext) {
    let fixture = staged();
    let url = fixture.bare_remote();
    let mut work = Workbench::open(cx, fixture);
    work.message("Push me");
    work.click("commit-and-push");
    work.drain();
    let remote = work.fixture.git(&["ls-remote", &url, "refs/heads/main"]);
    assert!(remote.starts_with(&work.fixture.git(&["rev-parse", "HEAD"])));
    assert_eq!(work.text(), "");
}

#[gpui::test]
fn a_failed_commit_does_not_push(cx: &mut TestAppContext) {
    let fixture = staged();
    let url = fixture.bare_remote();
    let mut work = Workbench::open(cx, fixture);
    work.hook("pre-commit", "commit refused");
    work.message("Must stay local");
    work.click("commit-and-push");
    work.drain();
    assert!(work.fixture.git(&["ls-remote", &url]).is_empty());
    assert_eq!(work.text(), "Must stay local");
}

#[gpui::test]
fn a_rejecting_hook_shows_its_output(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, staged());
    work.hook("pre-commit", "fixture rejects the commit");
    work.message("Update file");
    work.click("commit-submit");
    work.drain();
    assert!(work.visual.debug_bounds("commit-error").is_some());
    work.read(|view, _| {
        assert!(
            view.commit
                .model
                .as_ref()
                .unwrap()
                .error
                .as_ref()
                .unwrap()
                .contains("fixture rejects the commit")
        )
    });
}

#[gpui::test]
fn a_rejected_push_keeps_the_commit_and_offers_update_project(cx: &mut TestAppContext) {
    let fixture = staged();
    fixture.bare_remote();
    fixture.git(&["push", "-u", "origin", "main"]);
    let original = fixture.git(&["rev-parse", "HEAD"]);
    fixture.git(&["switch", "-c", "incoming"]);
    fixture.commit_file("incoming.txt", "incoming\n");
    fixture.git(&["push", "origin", "incoming:main"]);
    fixture.git(&["switch", "main"]);
    fs::write(fixture.root.join(FILE), "after\n").unwrap();
    fixture.git(&["add", "--", FILE]);
    let mut work = Workbench::open(cx, fixture);
    work.message("Local commit");
    work.click("commit-and-push");
    work.drain();
    assert_ne!(work.fixture.git(&["rev-parse", "HEAD"]), original);
    assert_eq!(work.text(), "");
    assert!(work.visual.debug_bounds("commit-error").is_some());
    assert!(work.visual.debug_bounds("commit-update").is_some());
}

#[gpui::test]
fn amend_of_a_pushed_commit_disables_commit_and_push(cx: &mut TestAppContext) {
    let fixture = staged();
    let url = fixture.bare_remote();
    fixture.git(&["push", "-u", "origin", "main"]);
    let head = fixture.git(&["rev-parse", "HEAD"]);
    let mut work = Workbench::open(cx, fixture);
    work.click("commit-amend");
    work.read(|view, _| {
        assert!(
            view.commit_push_blocker()
                .unwrap()
                .contains("already on the upstream")
        )
    });
    work.click("commit-and-push");
    work.drain();
    assert_eq!(work.fixture.git(&["rev-parse", "HEAD"]), head);
    assert!(
        work.fixture
            .git(&["ls-remote", &url, "refs/heads/main"])
            .starts_with(&head)
    );
    assert!(work.visual.debug_bounds("commit-update").is_none());
}

#[gpui::test]
fn pushing_without_a_status_change_refreshes_amend_eligibility(cx: &mut TestAppContext) {
    let fixture = staged();
    let remote = fixture.bare_remote();
    fixture.git(&["push", "-u", "origin", "main"]);
    let tip = fixture.git(&[
        "commit-tree",
        "HEAD^{tree}",
        "-p",
        "HEAD",
        "-m",
        "Local tip",
    ]);
    fixture.git(&["reset", "--soft", &tip]);
    let mut work = Workbench::open(cx, fixture);
    work.click("commit-amend");
    work.read(|view, _| assert_eq!(view.commit_push_blocker(), None));
    let (generation, builds) =
        work.read(|view, _| (view.git.status_generation, view.commit.model_builds));

    work.update(|view, _, cx| view.start_vcs_sync(crate::state::vcs::SyncOperation::Push, cx));
    work.drain();
    assert!(
        work.fixture
            .git(&["ls-remote", &remote, "refs/heads/main"])
            .starts_with(&tip)
    );
    work.read(|view, _| {
        assert_eq!(view.git.status_generation, generation);
        assert_eq!(view.commit.model_builds, builds);
        assert_eq!(
            view.commit_push_blocker(),
            Some("The current commit is already on the upstream branch")
        );
    });
}

#[gpui::test]
fn merge_message_refreshes_after_a_git_write_and_on_reopen(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.commit_file(FILE, "base\n");
    fixture.git(&["switch", "-c", "incoming"]);
    fixture.commit_file("incoming.txt", "incoming\n");
    fixture.git(&["switch", "main"]);
    fixture.git(&["merge", "--no-commit", "--no-ff", "incoming"]);
    let mut work = Workbench::open(cx, fixture);
    assert!(work.text().starts_with("Merge branch 'incoming'"));
    let builds = work.read(|view, _| view.commit.model_builds);

    work.update(|view, _, _| {
        assert!(view.git_write(
            "Update merge message",
            false,
            |repo, _, _| fs::write(repo.worktree().join(".git/MERGE_MSG"), "After write\n"),
            |_, result, _| result.unwrap(),
        ));
    });
    work.drain();
    assert_eq!(work.text().trim_end(), "After write");

    let message = work.fixture.root.join(".git/MERGE_MSG");
    let reopen = |work: &mut Workbench| {
        for _ in 0..2 {
            work.update(|view, window, cx| {
                view.toggle_tool_window(ToolWindowId::Commit, window, cx)
            });
            draw_workspace(work);
        }
        work.drain();
    };
    fs::write(&message, "After reopen\n").unwrap();
    reopen(&mut work);
    assert_eq!(work.text().trim_end(), "After reopen");

    work.message("My merge message");
    fs::write(message, "Discard this prefill\n").unwrap();
    reopen(&mut work);
    assert_eq!(work.text(), "My merge message");
    work.read(|view, _| assert_eq!(view.commit.model_builds, builds));
}

fn conflicted() -> Fixture {
    let fixture = Fixture::new();
    fixture.commit_file(FILE, "base\n");
    fixture.git(&["switch", "-c", "incoming"]);
    fixture.commit_file(FILE, "theirs\n");
    fixture.git(&["switch", "main"]);
    fixture.commit_file(FILE, "ours\n");
    assert!(tempest_git::fixture::git(&fixture.root, &["merge", "incoming"]).is_err());
    fixture
}

#[gpui::test]
fn conflicts_disable_commit_and_open_the_merge_view(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, conflicted());
    let index = work.row(Group::Conflicted, FILE);
    work.read(|view, _| assert!(!view.commit.model.as_ref().unwrap().can_commit()));
    work.click(selector("commit-file", index));
    work.visual.run_until_parked();
    work.read(|view, _| assert!(view.documents.active().unwrap().merge().is_some()));
}

#[gpui::test]
fn a_merge_with_nothing_new_can_still_be_committed(cx: &mut TestAppContext) {
    let fixture = conflicted();
    fixture.git(&["checkout", "--ours", "--", FILE]);
    fixture.git(&["add", "--", FILE]);
    assert!(fixture.git(&["diff", "--cached", "--name-only"]).is_empty());
    let mut work = Workbench::open(cx, fixture);
    assert!(work.text().contains("Merge branch 'incoming'"));
    work.click("commit-submit");
    work.drain();
    assert_eq!(
        work.fixture
            .git(&["show", "-s", "--format=%P", "HEAD"])
            .split_whitespace()
            .count(),
        2
    );
    assert_eq!(work.fixture.open().sequence().unwrap(), Sequence::None);
}

#[gpui::test]
#[ignore = "waits for real FSEvents delivery, which has no latency bound on a loaded host; run scripts/test-native-watch.sh"]
fn a_commit_made_in_the_dock_terminal_refreshes_the_list(cx: &mut TestAppContext) {
    let mut work = Workbench::open_themed(cx, staged(), Appearance::Dark, true);
    let git = std::env::split_paths(&work.fixture.path_env)
        .next()
        .unwrap()
        .join("git");
    // The write is external to the session. The Git watcher reports the new HEAD.
    let old = work.read(|view, _| match &view.git.state.repo {
        crate::state::git::Repo::Ready(ready) => ready.head.oid.clone(),
        _ => panic!("missing Git repo"),
    });
    work.terminal("\"$1\" commit -m 'From the terminal'; exec /bin/cat", git);
    let deadline = Instant::now() + Duration::from_secs(30);
    while !work.read(|view, _| {
        matches!(&view.git.state.repo, crate::state::git::Repo::Ready(ready)
            if ready.head.oid != old
                && ready.entries.iter().all(|entry| !matches!(entry, Entry::Tracked { .. })))
    }) {
        work.read(|view, _| {
            view.git
                .session
                .as_ref()
                .unwrap()
                .snapshots
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap()
        });
        work.visual.run_until_parked();
    }
    work.click("dock-tab-commit");
    work.drain();
    assert_ne!(work.fixture.open().status().unwrap().head.oid, old);
    assert_eq!(
        work.fixture.open().head_message().unwrap().unwrap().trim(),
        "From the terminal"
    );
    work.read(|view, _| assert!(view.commit.model.as_ref().unwrap().rows.is_empty()));
}

#[gpui::test]
fn the_panel_shows_its_empty_text_without_a_repository(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx, Fixture::new(), Appearance::Dark, false, false);
    work.update(|view, window, cx| view.toggle_tool_window(ToolWindowId::Commit, window, cx));
    assert!(work.visual.debug_bounds("dock-empty").is_some());
    work.read(|view, _| assert!(view.commit.model.is_none()));
}

fn two_hunks() -> (Fixture, String, String) {
    let fixture = Fixture::new();
    let original: String = (1..=60).map(|line| format!("line {line:02}\n")).collect();
    let first = original.replace("line 02", "first change");
    let both = first.replace("line 43", "second change");
    fixture.commit_file(FILE, &original);
    fs::write(fixture.root.join(FILE), &both).unwrap();
    (fixture, first, both)
}

#[gpui::test]
fn selecting_a_file_previews_its_git_hunks(cx: &mut TestAppContext) {
    let (fixture, _, _) = two_hunks();
    fixture.commit_file("another.txt", "old\n");
    fs::write(fixture.root.join("another.txt"), "new\n").unwrap();
    let mut work = Workbench::open(cx, fixture);
    work.select_file(Group::Unstaged, FILE);
    let git = work
        .fixture
        .open()
        .diff(DiffTarget::WorktreeVsIndex, Some(Path::new(FILE)))
        .unwrap();
    work.read(|view, _| {
        let model = view.commit.model.as_ref().unwrap();
        let preview = model.preview.as_ref().unwrap();
        assert_eq!(preview.row.path, Path::new(FILE));
        assert_eq!(preview.file, git[0]);
        assert_eq!(preview.rows.len(), 2);
        assert!(
            preview.rows[0]
                .iter()
                .any(|row| row.row.kind == RowKind::Added && row.text == b"first change\n")
        );
    });
    assert!(work.visual.debug_bounds("commit-hunk-0").is_some());
}

#[gpui::test]
fn preview_context_and_changed_lines_share_one_text_column(cx: &mut TestAppContext) {
    let (fixture, _, _) = two_hunks();
    let mut work = Workbench::open(cx, fixture);
    work.select_file(Group::Unstaged, FILE);
    let positions = [
        "commit-preview-text-1",
        "commit-preview-text-2",
        "commit-preview-text-3",
        "commit-preview-text-4",
    ]
    .map(|selector| work.visual.debug_bounds(selector).unwrap().left());
    // The first hunk starts with context, then a removal and an addition, then more context.
    assert_eq!(positions, [positions[0]; 4]);
}

#[gpui::test]
fn stage_hunk_moves_one_hunk_to_the_index(cx: &mut TestAppContext) {
    let (fixture, first, both) = two_hunks();
    let mut work = Workbench::open(cx, fixture);
    work.click("commit-hunk-action-0");
    work.drain();
    assert_eq!(work.fixture.git(&["show", ":file.txt"]), first.trim_end());
    assert_eq!(
        fs::read_to_string(work.fixture.root.join(FILE)).unwrap(),
        both
    );
    work.read(|view, _| {
        let preview = view
            .commit
            .model
            .as_ref()
            .unwrap()
            .preview
            .as_ref()
            .unwrap();
        assert_eq!(preview.row.group, Group::Unstaged);
        assert_eq!(preview.file.hunks.len(), 1);
    });
}

#[gpui::test]
fn unstage_hunk_on_a_staged_row(cx: &mut TestAppContext) {
    let (fixture, _, both) = two_hunks();
    fixture.git(&["add", "--", FILE]);
    let mut work = Workbench::open(cx, fixture);
    work.click("commit-hunk-action-0");
    work.drain();
    let index = work.fixture.git(&["show", ":file.txt"]);
    assert!(index.contains("line 02\n"));
    assert!(index.contains("second change\n"));
    assert_eq!(
        fs::read_to_string(work.fixture.root.join(FILE)).unwrap(),
        both
    );
}

#[gpui::test]
fn a_checked_line_is_the_only_line_staged(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.commit_file(FILE, "base\n");
    fs::write(fixture.root.join(FILE), "base\nfirst\nsecond\n").unwrap();
    let mut work = Workbench::open(cx, fixture);
    work.click("commit-line-0-2");
    work.read(|view, _| {
        assert_eq!(
            view.commit.model.as_ref().unwrap().selected_lines(0),
            vec![2]
        )
    });
    work.click("commit-lines-action-0");
    work.drain();
    assert_eq!(work.fixture.git(&["show", ":file.txt"]), "base\nsecond");
    assert_eq!(
        fs::read_to_string(work.fixture.root.join(FILE)).unwrap(),
        "base\nfirst\nsecond\n"
    );
}

#[gpui::test]
fn checked_lines_are_unstaged_from_a_staged_row(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.commit_file(FILE, "base\n");
    fs::write(fixture.root.join(FILE), "base\nfirst\nsecond\n").unwrap();
    fixture.git(&["add", "--", FILE]);
    let mut work = Workbench::open(cx, fixture);
    work.click("commit-line-0-1");
    work.read(|view, _| {
        assert_eq!(
            view.commit.model.as_ref().unwrap().selected_lines(0),
            vec![1]
        )
    });
    work.click("commit-lines-action-0");
    work.drain();
    assert_eq!(work.fixture.git(&["show", ":file.txt"]), "base\nsecond");
    assert_eq!(
        fs::read_to_string(work.fixture.root.join(FILE)).unwrap(),
        "base\nfirst\nsecond\n"
    );
}

#[gpui::test]
fn staging_the_rest_empties_the_unstaged_preview(cx: &mut TestAppContext) {
    let (fixture, _, both) = two_hunks();
    let mut work = Workbench::open(cx, fixture);
    for _ in 0..2 {
        work.click("commit-hunk-action-0");
        work.drain();
    }
    work.read(|view, _| {
        let model = view.commit.model.as_ref().unwrap();
        assert!(model.rows.iter().all(|row| row.group == Group::Staged));
        assert_eq!(model.preview.as_ref().unwrap().row.group, Group::Staged);
    });
    assert_eq!(work.fixture.git(&["show", ":file.txt"]), both.trim_end());
}

#[gpui::test]
fn a_dirty_open_file_is_saved_first(cx: &mut TestAppContext) {
    let (fixture, first, both) = two_hunks();
    let mut work = Workbench::open(cx, fixture);
    let path = work.fixture.root.join(FILE);
    work.update(|view, window, cx| {
        view.focus_editor(window, cx);
        view.open_document(path.clone(), cx);
    });
    work.keys("cmd-down");
    work.visual.simulate_input("editor draft");
    work.visual.run_until_parked();
    work.read(|view, _| assert!(view.documents.active().unwrap().dirty));
    assert_eq!(fs::read_to_string(&path).unwrap(), both);
    work.click("dock-tab-commit");
    work.click("commit-hunk-action-0");
    work.drain();
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        format!("{both}editor draft")
    );
    assert_eq!(work.fixture.git(&["show", ":file.txt"]), first.trim_end());
    work.read(|view, _| {
        assert!(!view.documents.active().unwrap().dirty);
        assert!(!view.commit.model.as_ref().unwrap().busy);
    });
}

#[gpui::test]
fn a_stale_preview_is_refetched_with_a_notice(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, changed());
    let (held, ongoing) = mpsc::channel();
    let (release, waiting) = mpsc::channel();
    work.update(|view, _, _| {
        assert!(view.git_write(
            "Hold write queue",
            false,
            move |_, _, _| {
                held.send(()).unwrap();
                waiting.recv_timeout(WAIT).unwrap();
                Ok::<(), GitError>(())
            },
            |_, result, _| result.unwrap(),
        ));
    });
    ongoing.recv_timeout(WAIT).unwrap();
    work.click("commit-hunk-action-0");
    fs::write(work.fixture.root.join(FILE), "moved\n").unwrap();
    release.send(()).unwrap();
    work.drain();
    assert_eq!(work.fixture.git(&["show", ":file.txt"]), "before");
    assert!(work.visual.debug_bounds("commit-error").is_some());
    work.read(|view, _| {
        let model = view.commit.model.as_ref().unwrap();
        assert_eq!(model.error.as_deref(), Some("Changes moved — select again"));
        assert!(
            model.preview.as_ref().unwrap().rows[0]
                .iter()
                .any(|row| row.text == b"moved\n")
        );
    });
}

#[gpui::test]
fn an_unversioned_file_has_no_line_boxes(cx: &mut TestAppContext) {
    let fixture = changed();
    fs::write(fixture.root.join("new.txt"), "one\ntwo\n").unwrap();
    let mut work = Workbench::open(cx, fixture);
    work.select_file(Group::Unversioned, "new.txt");
    work.read(|view, _| {
        let preview = view
            .commit
            .model
            .as_ref()
            .unwrap()
            .preview
            .as_ref()
            .unwrap();
        assert_eq!(preview.row.group, Group::Unversioned);
        assert!(
            preview.rows[0]
                .iter()
                .all(|row| row.row.kind == RowKind::Added)
        );
    });
    assert!(work.visual.debug_bounds("commit-preview-line-1").is_some());
    assert!(work.visual.debug_bounds("commit-line-0-0").is_none());
    assert!(work.visual.debug_bounds("commit-hunk-action-0").is_none());
    work.keys("alt-cmd-a");
    work.drain();
    assert_eq!(work.fixture.git(&["show", ":new.txt"]), "one\ntwo");
}

#[gpui::test]
fn space_and_the_shortcut_drive_staging_from_the_keyboard(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, changed());
    for key in ["tab", "down", "space"] {
        work.keys(key);
    }
    work.read(|view, _| {
        assert_eq!(
            view.commit.model.as_ref().unwrap().selected_lines(0),
            vec![0]
        )
    });
    work.keys("alt-cmd-a");
    work.drain();
    assert_eq!(work.fixture.git(&["show", ":file.txt"]), "");
    assert_eq!(
        fs::read_to_string(work.fixture.root.join(FILE)).unwrap(),
        "after\n"
    );
}

#[gpui::test]
fn the_preview_fills_the_panel_height_at_the_default_and_minimum_dock_heights(
    cx: &mut TestAppContext,
) {
    let (fixture, _, _) = two_hunks();
    let mut work = Workbench::open(cx, fixture);
    let heights = work.read(|_, cx| {
        let metric = &cx.global::<ThemeAdapter>().scales.metric;
        [metric.dock_height_default, metric.dock_height_min]
    });
    let border = work.read(|_, cx| length(cx.global::<ThemeAdapter>().scales.border.hairline));
    for height in heights {
        work.update(|view, window, cx| {
            view.resize_dock(height, cx.global::<ThemeAdapter>(), window);
            cx.notify();
        });
        let panel = work.visual.debug_bounds("dock-panel").unwrap();
        let preview = work.visual.debug_bounds("commit-preview").unwrap();
        assert_eq!(preview.top(), panel.top() + border);
        assert_eq!(preview.bottom(), panel.bottom());
        assert!(work.visual.debug_bounds("commit-hunk-0").is_some());
    }
}

#[gpui::test]
fn double_click_opens_the_read_only_diff_tab(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, changed());
    work.open_diff(Group::Unstaged, FILE);
    assert_eq!(work.diff_base(), DiffBase::WorktreeVsIndex);
    work.read(|view, _| {
        assert!(!view.action_context().editor_focused);
        assert!(view.action_context().read_only);
    });
    assert!(work.visual.debug_bounds("git-diff").is_some());
}

#[gpui::test]
fn double_click_on_a_staged_row_shows_index_against_head(cx: &mut TestAppContext) {
    let fixture = staged();
    fs::write(fixture.root.join(FILE), "unstaged\n").unwrap();
    let mut work = Workbench::open(cx, fixture);
    work.open_diff(Group::Staged, FILE);
    assert_eq!(work.diff_base(), DiffBase::IndexVsHead);
    work.read(|view, _| {
        let tab = view.documents.active().unwrap().diff().unwrap();
        let diff = tab.content.as_ref().unwrap().as_ref().unwrap();
        assert_eq!(diff.left.line(0), "before");
        assert_eq!(diff.right.line(0), "after");
    });
}

#[gpui::test]
fn a_deleted_file_opens_from_the_commit_window(cx: &mut TestAppContext) {
    let fixture = changed();
    fs::remove_file(fixture.root.join(FILE)).unwrap();
    let mut work = Workbench::open(cx, fixture);
    work.open_diff(Group::Unstaged, FILE);
    assert_eq!(work.diff_base(), DiffBase::WorktreeVsIndex);
    work.read(|view, _| {
        let doc = view.documents.active().unwrap();
        assert!(doc.file.is_none());
        assert!(doc.diff().unwrap().content.as_ref().unwrap().is_ok());
    });
}

#[gpui::test]
fn the_diff_tab_has_no_staging_controls(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, changed());
    work.open_diff(Group::Unstaged, FILE);
    work.update(|view, window, cx| view.hide_tool_window(window, cx));
    assert!(work.visual.debug_bounds("diff-row-0").is_some());
    assert!(work.visual.debug_bounds("commit-hunk-action-0").is_none());
    assert!(work.visual.debug_bounds("commit-line-0-0").is_none());
    work.keys("alt-cmd-a");
    assert_eq!(work.fixture.git(&["show", ":file.txt"]), "before");
}

#[gpui::test]
fn stage_selection_from_the_palette_uses_the_selected_file(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, changed());
    work.keys("shift-cmd-p");
    work.visual.simulate_input("Stage Selection");
    work.visual.run_until_parked();
    work.read(|view, _| {
        let popup = view.popup.as_ref().expect("palette");
        let index = popup.state.filtered[popup.state.selected.unwrap()].index;
        assert_eq!(
            popup.actions[index],
            crate::state::actions::ActionId::StageSelection
        );
    });
    work.keys("enter");
    work.visual.update(|window, app| {
        assert!(window.simulate_next_frame(app) > 0);
    });
    work.visual.run_until_parked();
    work.drain();
    assert_eq!(work.fixture.git(&["show", ":file.txt"]), "after");
}

#[gpui::test]
fn a_staged_rename_accepts_more_edits_and_unstages_both_paths(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let original = "original line one\noriginal line two\noriginal line three\n";
    fixture.commit_file(FILE, original);
    fixture.git(&["mv", FILE, "renamed.txt"]);
    fs::write(
        fixture.root.join("renamed.txt"),
        format!("{original}edit\n"),
    )
    .unwrap();
    let mut work = Workbench::open(cx, fixture);
    work.checkbox(Group::Unstaged, "renamed.txt");
    assert_eq!(
        work.fixture.git(&["show", ":renamed.txt"]),
        format!("{original}edit")
    );
    work.checkbox(Group::Staged, "renamed.txt");
    assert_eq!(
        work.fixture.git(&["show", ":file.txt"]),
        original.trim_end()
    );
    assert!(
        work.fixture
            .git(&["diff", "--cached", "--name-only"])
            .is_empty()
    );
}

#[gpui::test]
fn the_commit_scenes_arrange_in_both_squall_themes(cx: &mut TestAppContext) {
    for appearance in [Appearance::Dark, Appearance::Light] {
        let fixture = staged();
        fs::write(fixture.root.join(FILE), "after\nworktree\n").unwrap();
        fs::write(fixture.root.join("notes.txt"), "new\n").unwrap();
        let mut work = Workbench::new(cx, fixture, appearance, true, false);
        for scene in [
            GitScene::CommitWindow,
            GitScene::CommitComposing,
            GitScene::CommitAmend,
        ] {
            for _ in 0..6 {
                work.update(|view, window, cx| view.advance_commit_scene(scene, window, cx));
                work.drain();
                if work.read(|view, _| view.commit_scene_ready(scene)) {
                    break;
                }
            }
            assert!(
                work.read(|view, _| view.commit_scene_ready(scene)),
                "{scene:?} in {appearance:?}"
            );
            if scene == GitScene::CommitComposing {
                work.keys("escape");
            }
        }
    }
}

fn hold_index_lock(fixture: &Fixture) -> PathBuf {
    let lock = fixture.root.join(".git/index.lock");
    fs::write(&lock, "").unwrap();
    lock
}

#[gpui::test]
fn a_held_index_lock_fails_the_commit_and_keeps_the_message(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, staged());
    let head = work.fixture.git(&["rev-parse", "HEAD"]);
    work.message("Stays as a draft");
    let lock = hold_index_lock(&work.fixture);
    work.click("commit-submit");
    work.drain();
    assert!(lock.is_file());
    assert_eq!(work.fixture.git(&["rev-parse", "HEAD"]), head);
    assert_eq!(work.text(), "Stays as a draft");
    work.read(|view, _| {
        let error = view.commit.model.as_ref().unwrap().error.clone();
        assert!(error.is_some(), "the panel names the failure");
    });
}

#[gpui::test]
fn commit_and_push_with_a_held_index_lock_pushes_nothing(cx: &mut TestAppContext) {
    let fixture = staged();
    let url = fixture.bare_remote();
    let mut work = Workbench::open(cx, fixture);
    let head = work.fixture.git(&["rev-parse", "HEAD"]);
    work.message("Must stay local");
    let lock = hold_index_lock(&work.fixture);
    work.click("commit-and-push");
    work.drain();
    assert!(lock.is_file());
    assert_eq!(work.fixture.git(&["rev-parse", "HEAD"]), head);
    assert!(work.fixture.git(&["ls-remote", &url]).is_empty());
    assert_eq!(work.text(), "Must stay local");
}

#[gpui::test]
fn amend_with_a_held_index_lock_keeps_the_old_commit(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, changed());
    let head = work.fixture.git(&["rev-parse", "HEAD"]);
    work.click("commit-amend");
    work.message("Reworded subject");
    let lock = hold_index_lock(&work.fixture);
    work.click("commit-submit");
    work.drain();
    assert!(lock.is_file());
    assert_eq!(work.fixture.git(&["rev-parse", "HEAD"]), head);
    assert_eq!(
        work.fixture.open().head_message().unwrap().unwrap().trim(),
        FILE
    );
    assert_eq!(work.text(), "Reworded subject");
}

#[gpui::test]
fn line_staging_with_a_held_index_lock_leaves_the_index(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.commit_file(FILE, "base\n");
    fs::write(fixture.root.join(FILE), "base\nfirst\nsecond\n").unwrap();
    let mut work = Workbench::open(cx, fixture);
    work.click("commit-line-0-2");
    let lock = hold_index_lock(&work.fixture);
    work.click("commit-lines-action-0");
    work.drain();
    assert!(lock.is_file());
    fs::remove_file(&lock).unwrap();
    assert_eq!(work.fixture.git(&["show", ":file.txt"]), "base");
    assert_eq!(
        fs::read_to_string(work.fixture.root.join(FILE)).unwrap(),
        "base\nfirst\nsecond\n"
    );
    work.read(|view, _| {
        assert_eq!(
            view.git.state.result_line.as_deref(),
            Some("Another Git command is using the repository — try again"),
        );
    });
}

#[gpui::test]
fn close_project_stops_a_held_pre_commit_hook(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, staged());
    let hook = work.fixture.sleeping_hook("pre-commit");
    work.message("Update file");
    work.click("commit-submit");
    let socket = hook.wait_until_running();

    work.update(|view, window, cx| view.request_close_project(window, cx));
    crate::git_test_support::wait_for_welcome(&mut work.visual);
    crate::git_test_support::assert_hook_stopped(socket, "Close Project");
    assert_eq!(work.fixture.git(&["show", "HEAD:file.txt"]), "before");
}

#[gpui::test]
fn app_quit_stops_a_held_pre_commit_hook(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, staged());
    let hook = work.fixture.sleeping_hook("pre-commit");
    work.message("Update file");
    work.click("commit-submit");
    let socket = hook.wait_until_running();

    cx.quit();
    crate::git_test_support::assert_hook_stopped(socket, "app quit");
    assert_eq!(work.fixture.git(&["show", "HEAD:file.txt"]), "before");
}

// The probe uses the real workspace renderer with a deterministic adopted snapshot.
fn large_untracked_workbench(cx: &mut TestAppContext) -> (Workbench, crate::state::git::Ready) {
    use crate::state::git::Ready;
    use tempest_git::Head;

    let mut work = Workbench::new(cx, Fixture::new(), Appearance::Dark, false, false);
    let ready = Ready {
        worktree: work.fixture.root.clone(),
        head: Head {
            branch: Some("main".into()),
            oid: None,
        },
        entries: (0..5_000)
            .map(|index| Entry::Untracked {
                path: format!("file-{index:04}.txt").into(),
            })
            .collect(),
        sequence: Sequence::None,
    };
    work.update(|view, window, cx| {
        view.test_apply_git_status(ready.clone(), cx);
        if !view.dock.showing(ToolWindowId::Commit) {
            view.toggle_tool_window(ToolWindowId::Commit, window, cx);
        }
    });
    (work, ready)
}

fn draw_workspace(work: &mut Workbench) {
    work.visual.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });
}

#[gpui::test]
fn commit_regression_virtualizes_large_untracked_list(cx: &mut TestAppContext) {
    let (mut work, ready) = large_untracked_workbench(cx);
    draw_workspace(&mut work);
    work.read(|view, _| {
        assert!(view.dock.showing(ToolWindowId::Commit));
        assert_eq!(
            view.commit.model.as_ref().unwrap().rows.len(),
            ready.entries.len()
        );
    });
    let painted = (0..ready.entries.len())
        .filter(|&index| {
            work.visual
                .debug_bounds(selector("commit-file", index))
                .is_some()
        })
        .count();
    assert!((1..=200).contains(&painted), "painted {painted} file rows");
    eprintln!(
        "Painted {painted} of {} commit file rows",
        ready.entries.len()
    );

    // Starting from an offscreen selection, the next arrow key reveals the next file.
    work.update(|view, _, _| view.commit.model.as_mut().unwrap().select(2_500));
    work.keys("down");
    work.read(|view, _| {
        assert_eq!(
            view.commit.model.as_ref().unwrap().selected,
            Some((Group::Unversioned, "file-2501.txt".into())),
        );
    });
    let row = work.visual.debug_bounds("commit-file-2501").unwrap();
    let list = work.visual.debug_bounds("commit-files").unwrap();
    assert!(row.top() >= list.top() && row.bottom() <= list.bottom());
}

#[gpui::test]
fn commit_regression_reuses_model_when_status_is_unchanged(cx: &mut TestAppContext) {
    let (mut work, mut ready) = large_untracked_workbench(cx);
    draw_workspace(&mut work);
    let builds = work.read(|view, _| view.commit.model_builds);
    assert_eq!(builds, 1);

    draw_workspace(&mut work);
    work.update(|view, _, cx| view.test_apply_git_status(ready.clone(), cx));
    draw_workspace(&mut work);

    assert_eq!(
        work.read(|view, _| view.commit.model_builds),
        builds,
        "an unchanged Git status must not rebuild the Commit model"
    );
    work.read(|view, _| assert!(!view.action_context().git_conflicts));

    let original = ready.clone();
    ready.entries.push(Entry::Conflicted {
        path: "conflict.txt".into(),
        kind: tempest_git::ConflictKind::BothModified,
        stages: [None, None, None],
    });
    work.update(|view, _, cx| view.test_apply_git_status(ready, cx));
    draw_workspace(&mut work);
    work.read(|view, _| {
        assert_eq!(view.commit.model_builds, builds + 1);
        assert!(view.action_context().git_conflicts);
    });

    work.update(|view, _, cx| view.test_apply_git_status(original, cx));
    work.read(|view, _| assert!(!view.action_context().git_conflicts));
}

fn tracked(path: &str, index: tempest_git::Change, worktree: tempest_git::Change) -> Entry {
    Entry::Tracked {
        path: path.into(),
        orig_path: None,
        index,
        worktree,
    }
}

fn adopted(work: &Workbench, entries: Vec<Entry>) -> crate::state::git::Ready {
    crate::state::git::Ready {
        worktree: work.fixture.root.clone(),
        head: tempest_git::Head {
            branch: Some("main".into()),
            oid: None,
        },
        entries,
        sequence: Sequence::None,
    }
}

fn adopt(work: &mut Workbench, entries: Vec<Entry>) {
    let ready = adopted(work, entries);
    work.update(|view, window, cx| {
        view.test_apply_git_status(ready, cx);
        if !view.dock.showing(ToolWindowId::Commit) {
            view.toggle_tool_window(ToolWindowId::Commit, window, cx);
        }
    });
    draw_workspace(work);
}

fn assert_row_visible(work: &mut Workbench, index: usize) {
    let row = work
        .visual
        .debug_bounds(selector("commit-file", index))
        .unwrap_or_else(|| panic!("commit-file-{index} is not painted"));
    let list = work.visual.debug_bounds("commit-files").unwrap();
    assert!(
        row.top() >= list.top() && row.bottom() <= list.bottom(),
        "commit-file-{index} is clipped: {row:?} in {list:?}"
    );
}

fn selected(work: &Workbench) -> Option<(Group, PathBuf)> {
    work.read(|view, _| view.commit.model.as_ref().unwrap().selected.clone())
}

#[gpui::test]
fn commit_arrow_keys_cross_group_headers_in_a_long_list(cx: &mut TestAppContext) {
    use tempest_git::Change::{Modified, Unmodified};

    let mut work = Workbench::new(cx, Fixture::new(), Appearance::Dark, false, false);
    let entries = (0..1_000)
        .map(|i| tracked(&format!("s-{i:04}"), Modified, Unmodified))
        .chain((0..1_000).map(|i| tracked(&format!("u-{i:04}"), Unmodified, Modified)))
        .chain((0..1_000).map(|i| Entry::Untracked {
            path: format!("f-{i:04}").into(),
        }))
        .collect();
    adopt(&mut work, entries);

    // Up from the first Unversioned file, which is below the viewport, crosses
    // the Unversioned header and must scroll the last Unstaged file into view.
    work.update(|view, _, _| view.commit.model.as_mut().unwrap().select(2_000));
    work.keys("up");
    assert_eq!(selected(&work), Some((Group::Unstaged, "u-0999".into())));
    assert_row_visible(&mut work, 1_999);

    // Down crosses the header again; one header row separates the two groups.
    work.keys("down");
    assert_eq!(selected(&work), Some((Group::Unversioned, "f-0000".into())));
    assert_row_visible(&mut work, 2_000);
    let last = work.visual.debug_bounds("commit-file-1999").unwrap();
    let first = work.visual.debug_bounds("commit-file-2000").unwrap();
    assert_eq!(first.top() - last.bottom(), first.size.height);

    // Down from the last Staged file, now above the viewport, reveals the first
    // Unstaged file below two headers.
    work.update(|view, _, _| view.commit.model.as_mut().unwrap().select(999));
    work.keys("down");
    assert_eq!(selected(&work), Some((Group::Unstaged, "u-0000".into())));
    assert_row_visible(&mut work, 1_000);

    // A click on a painted row after the headers selects that file, not a neighbour.
    work.click(selector("commit-file", 1_001));
    assert_eq!(selected(&work), Some((Group::Unstaged, "u-0001".into())));
}

#[gpui::test]
fn commit_list_with_no_changes_is_empty_and_ignores_arrows(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx, Fixture::new(), Appearance::Dark, false, false);
    adopt(&mut work, Vec::new());
    assert!(work.visual.debug_bounds("commit-files").is_some());
    assert!(work.visual.debug_bounds("commit-file-0").is_none());
    work.keys("down");
    work.keys("up");
    assert_eq!(selected(&work), None);

    adopt(
        &mut work,
        vec![Entry::Untracked {
            path: "new.txt".into(),
        }],
    );
    assert_row_visible(&mut work, 0);
    assert_eq!(
        selected(&work),
        Some((Group::Unversioned, "new.txt".into()))
    );
}

#[gpui::test]
fn commit_model_follows_status_changes_that_keep_the_count(cx: &mut TestAppContext) {
    use tempest_git::Change::{Modified, Renamed, Unmodified};

    let mut work = Workbench::new(cx, Fixture::new(), Appearance::Dark, false, false);
    let rows = |work: &Workbench| {
        work.read(|view, _| {
            view.commit
                .model
                .as_ref()
                .unwrap()
                .rows
                .iter()
                .map(|row| (row.group, row.path.clone(), row.orig_path.clone()))
                .collect::<Vec<_>>()
        })
    };
    let builds = |work: &Workbench| work.read(|view, _| view.commit.model_builds);

    adopt(&mut work, vec![tracked("a.txt", Modified, Unmodified)]);
    assert_eq!(rows(&work), [(Group::Staged, "a.txt".into(), None)]);
    let first = builds(&work);

    // Staged to unstaged keeps the path and the count.
    adopt(&mut work, vec![tracked("a.txt", Unmodified, Modified)]);
    assert_eq!(rows(&work), [(Group::Unstaged, "a.txt".into(), None)]);
    assert_eq!(builds(&work), first + 1);

    // A rename keeps the count and changes the path.
    adopt(
        &mut work,
        vec![Entry::Tracked {
            path: "b.txt".into(),
            orig_path: Some("a.txt".into()),
            index: Renamed,
            worktree: Unmodified,
        }],
    );
    assert_eq!(
        rows(&work),
        [(Group::Staged, "b.txt".into(), Some("a.txt".into()))]
    );
    assert_eq!(builds(&work), first + 2);

    // A status change while the panel is hidden is shown when it reopens.
    work.update(|view, window, cx| view.toggle_tool_window(ToolWindowId::Commit, window, cx));
    draw_workspace(&mut work);
    work.read(|view, _| assert!(!view.dock.showing(ToolWindowId::Commit)));
    let hidden = adopted(
        &work,
        vec![Entry::Untracked {
            path: "c.txt".into(),
        }],
    );
    work.update(|view, _, cx| view.test_apply_git_status(hidden, cx));
    draw_workspace(&mut work);
    work.update(|view, window, cx| view.toggle_tool_window(ToolWindowId::Commit, window, cx));
    draw_workspace(&mut work);
    assert_eq!(rows(&work), [(Group::Unversioned, "c.txt".into(), None)]);
    assert_row_visible(&mut work, 0);
}

#[gpui::test]
fn conflict_flag_follows_a_merge_starting_and_ending(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.commit_file(FILE, "base\n");
    fixture.git(&["switch", "-c", "incoming"]);
    fixture.commit_file(FILE, "theirs\n");
    fixture.git(&["switch", "main"]);
    fixture.commit_file(FILE, "ours\n");
    let mut work = Workbench::open(cx, fixture);
    let refresh = |work: &mut Workbench| {
        work.read(|view, _| view.request_git_status());
        work.visual.run_until_parked();
        work.drain();
    };
    let conflicts = |work: &Workbench| work.read(|view, _| view.action_context().git_conflicts);
    assert!(!conflicts(&work));

    assert!(tempest_git::fixture::git(&work.fixture.root, &["merge", "incoming"]).is_err());
    refresh(&mut work);
    assert!(
        conflicts(&work),
        "a conflicted merge must enable conflict actions"
    );
    work.row(Group::Conflicted, FILE);

    work.fixture.git(&["merge", "--abort"]);
    refresh(&mut work);
    assert!(
        !conflicts(&work),
        "an aborted merge must clear conflict actions"
    );
    work.read(|view, _| {
        assert!(
            view.commit
                .model
                .as_ref()
                .unwrap()
                .rows
                .iter()
                .all(|row| row.group != Group::Conflicted)
        )
    });
}

#[gpui::test]
fn untracked_preview_reports_oversize_files_and_keeps_non_utf8_text(cx: &mut TestAppContext) {
    let fixture = changed();
    fs::write(fixture.root.join("big.log"), vec![b'a'; 1024 * 1024 + 1]).unwrap();
    fs::write(fixture.root.join("latin.txt"), b"caf\xe9\ncr\xe8me\n").unwrap();
    let mut work = Workbench::open(cx, fixture);

    work.select_file(Group::Unversioned, "big.log");
    work.drain();
    work.read(|view, _| {
        let model = view.commit.model.as_ref().unwrap();
        assert!(model.preview.is_none());
        assert_eq!(model.error, None, "a preview failure is not a commit error");
    });

    work.select_file(Group::Unversioned, "latin.txt");
    work.drain();
    work.read(|view, _| {
        let preview = view.commit.model.as_ref().unwrap().preview.clone().unwrap();
        assert!(!preview.file.binary);
        assert_eq!(
            preview.rows[0]
                .iter()
                .map(|row| row.text.clone())
                .collect::<Vec<_>>(),
            [b"caf\xe9\n".to_vec(), b"cr\xe8me\n".to_vec()]
        );
    });
}

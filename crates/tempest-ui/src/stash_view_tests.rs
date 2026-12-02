use std::{
    fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    sync::mpsc,
};

use gpui::{
    Context, Entity, EntityInputHandler, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent,
    TestAppContext, VisualTestContext, Window,
};

use crate::{
    actions,
    foundation::Foundation,
    git_test_support::{Fixture, WAIT, assert_hook_stopped},
    git_tests::mount,
    state::{
        dialog::{Choice, Dialog},
        git_view::{DiffBase, DiffMode},
        git_window::Tab,
        scenes::GitScene,
        stash::{FormFocus, tests::entry},
        theme::Appearance,
    },
    theme_adapter::ThemeAdapter,
};

struct Workbench {
    owner: Entity<Foundation>,
    visual: VisualTestContext,
}

impl Workbench {
    fn new(fixture: &Fixture, cx: &mut TestAppContext) -> Self {
        let owner = mount(fixture, cx);
        let window = cx.update(|app| app.windows()[0]);
        Self {
            owner,
            visual: VisualTestContext::from_window(window, cx),
        }
    }

    fn update<R>(
        &mut self,
        f: impl FnOnce(&mut Foundation, &mut Window, &mut Context<Foundation>) -> R,
    ) -> R {
        self.visual
            .update(|window, cx| self.owner.update(cx, |view, cx| f(view, window, cx)))
    }

    fn read(&self, f: impl FnOnce(&Foundation)) {
        self.owner.read_with(&self.visual, |view, _| f(view));
    }

    fn draw(&mut self) {
        self.visual.run_until_parked();
        self.visual.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
    }

    fn drain(&mut self) {
        self.read(|view| view.git.session.as_ref().unwrap().drain());
        self.draw();
    }

    fn show(&mut self) {
        self.update(|view, window, cx| view.show_git_tab(Tab::Stash, window, cx));
        self.draw();
    }

    fn open_project(&mut self, fixture: &Fixture, root: &Path) {
        fixture.trust(root);
        self.update(|view, _, cx| {
            view.lsp_environment.path = fixture.path_env.clone();
            view.open_project(root.to_owned(), cx);
            view.begin_folder_trust(fixture.support.clone(), cx);
        });
        self.visual.run_until_parked();
        self.drain();
    }

    fn open_dialog(&mut self) {
        self.draw();
        self.update(|_, window, cx| window.dispatch_action(Box::new(actions::StashChanges), cx));
        self.draw();
        assert!(self.visual.debug_bounds("stash-message").is_some());
    }

    fn keys(&mut self, keys: &str) {
        self.visual.simulate_keystrokes(keys);
        self.draw();
    }

    fn click(&mut self, selector: &'static str, count: usize) {
        let position = self
            .visual
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("missing {selector}"))
            .center();
        self.visual.simulate_event(MouseDownEvent {
            button: MouseButton::Left,
            position,
            modifiers: Modifiers::default(),
            click_count: count,
            first_mouse: false,
        });
        self.visual.simulate_event(MouseUpEvent {
            button: MouseButton::Left,
            position,
            modifiers: Modifiers::default(),
            click_count: count,
        });
        self.draw();
    }

    fn mark(&mut self, text: &str) {
        self.update(|view, window, cx| {
            view.replace_and_mark_text_in_range(None, text, None, window, cx);
            let range = view.marked_text_range(window, cx).unwrap();
            assert_eq!(range.end - range.start, text.encode_utf16().count());
            let bounds = view.input.line_bounds.unwrap();
            assert!(
                view.bounds_for_range(range, bounds, window, cx)
                    .unwrap()
                    .size
                    .width
                    > gpui::Pixels::ZERO
            );
        });
        self.draw();
    }
}

fn create_stack(fixture: &Fixture, include_untracked: bool) {
    fixture.commit_file("cache.txt", "base\n");
    fs::write(fixture.root.join("cache.txt"), "stashed\n").unwrap();
    if include_untracked {
        fs::write(fixture.root.join("notes.txt"), "untracked\n").unwrap();
    }
    fixture.git(&["stash", "push", "-u", "-m", "Cache changes"]);
}

#[gpui::test]
fn create_with_keep_index_keeps_the_staged_change(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.commit_file("cache.txt", "original\n");
    fs::write(fixture.root.join("cache.txt"), "staged\n").unwrap();
    fixture.git(&["add", "cache.txt"]);
    fs::write(fixture.root.join("cache.txt"), "staged\nunstaged\n").unwrap();
    let mut work = Workbench::new(&fixture, cx);
    work.open_dialog();
    work.update(|view, window, cx| {
        view.replace_text_in_range(None, "Keep staged cache", window, cx);
    });
    work.click("stash-keep-index", 1);
    work.click("stash-create", 1);
    work.drain();
    assert_eq!(fixture.git(&["show", ":cache.txt"]), "staged");
    assert_eq!(
        fs::read_to_string(fixture.root.join("cache.txt")).unwrap(),
        "staged\n"
    );
    assert_eq!(
        fixture.git(&["show", "stash@{0}:cache.txt"]),
        "staged\nunstaged"
    );
    work.read(|view| {
        assert!(view.git.stash.form.is_none());
        assert!(view.git_tab_showing(Tab::Stash));
        assert_eq!(view.git.stash.list.rows[0].message, "Keep staged cache");
    });
}

#[gpui::test]
fn include_untracked_stashes_the_untracked_file(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.commit_file("cache.txt", "original\n");
    let path = fixture.root.join("notes.txt");
    fs::write(&path, "new note\n").unwrap();
    let mut work = Workbench::new(&fixture, cx);
    work.open_dialog();
    work.keys("tab tab space enter");
    work.drain();
    assert!(!path.exists());
    assert_eq!(fixture.git(&["show", "stash@{0}^3:notes.txt"]), "new note");
}

#[gpui::test]
fn cancelling_stash_creation_reaps_the_write_and_keeps_the_worktree(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.commit_file("cache.txt", "original\n");
    let path = fixture.root.join("cache.txt");
    fs::write(&path, "work in progress\n").unwrap();
    let hook = fixture.sleeping_hook("reference-transaction");
    let mut work = Workbench::new(&fixture, cx);
    work.open_dialog();
    work.keys("enter");
    let socket = hook.wait_until_running();
    work.draw();
    work.click("stash-cancel-write", 1);
    work.drain();
    assert_hook_stopped(socket, "Cancel Stash");
    work.read(|view| assert!(!view.git_write_pending()));
    assert!(fixture.open().stash_list().unwrap().is_empty());
    assert_eq!(fs::read_to_string(&path).unwrap(), "work in progress\n");
}

#[gpui::test]
fn telex_in_the_message_field_marks_commits_and_clears(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.commit_file("cache.txt", "original\n");
    fs::write(fixture.root.join("cache.txt"), "staged later\n").unwrap();
    let mut work = Workbench::new(&fixture, cx);
    work.open_dialog();
    work.mark("tiếng");
    work.read(|view| {
        let input = view.stash_text().unwrap();
        assert_eq!(input.text(), "tiếng");
        assert!(input.buffer.serialize().is_empty());
    });
    work.keys("escape");
    work.read(|view| assert!(view.stash_text().unwrap().text().is_empty()));
    work.mark("tiếng");
    work.keys("tab");
    work.read(|view| {
        assert_eq!(
            view.git.stash.form.as_ref().unwrap().model.focus,
            FormFocus::Message
        );
        let input = view.stash_text().unwrap();
        assert!(input.composition().is_none());
        assert_eq!(input.buffer.serialize(), "tiếng");
    });
    work.keys("cmd-a");
    work.mark("Việt");
    work.keys("enter");
    work.read(|view| {
        let input = view.stash_text().unwrap();
        assert!(input.composition().is_none());
        assert_eq!(input.buffer.serialize(), "Việt");
    });
    assert!(fixture.open().stash_list().unwrap().is_empty());
    work.keys("enter");
    work.drain();
    assert_eq!(fixture.open().stash_list().unwrap()[0].message, "Việt");
}

#[gpui::test]
fn drop_asks_first_and_cancel_keeps_the_stash(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    create_stack(&fixture, false);
    let target = fixture.git(&["rev-parse", "refs/stash"]);
    let mut work = Workbench::new(&fixture, cx);
    work.show();
    work.click("stash-drop", 1);
    work.read(|view| assert!(view.dialog.as_ref().is_some_and(Dialog::is_stash_drop)));
    assert!(work.visual.debug_bounds("modal-panel").is_some());
    assert_eq!(fixture.git(&["rev-parse", "refs/stash"]), target);
    work.keys("enter");
    work.read(|view| assert!(view.dialog.is_none()));
    assert_eq!(fixture.git(&["rev-parse", "refs/stash"]), target);
    work.click("stash-drop", 1);

    // Change the stack index while the question is open.
    fs::write(fixture.root.join("cache.txt"), "newer\n").unwrap();
    fixture.git(&["stash", "push", "-m", "Newer"]);
    work.read(Foundation::request_git_status);
    work.drain();
    work.keys("tab enter");
    work.drain();
    let rows = fixture.open().stash_list().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].message, "Newer");
}

#[gpui::test]
fn apply_keeps_the_stash_and_pop_removes_it(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    create_stack(&fixture, false);
    let mut work = Workbench::new(&fixture, cx);
    work.show();
    work.click("stash-apply", 1);
    work.drain();
    assert_eq!(
        fs::read_to_string(fixture.root.join("cache.txt")).unwrap(),
        "stashed\n"
    );
    assert_eq!(fixture.open().stash_list().unwrap().len(), 1);
    fixture.git(&["restore", "cache.txt"]);
    work.click("stash-pop", 1);
    work.drain();
    assert_eq!(
        fs::read_to_string(fixture.root.join("cache.txt")).unwrap(),
        "stashed\n"
    );
    assert!(fixture.open().stash_list().unwrap().is_empty());
    assert!(work.visual.debug_bounds("git-empty-No stashes").is_some());
}

#[gpui::test]
fn a_conflicted_pop_lists_the_conflicted_paths(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    create_stack(&fixture, false);
    fixture.commit_file("cache.txt", "conflicting\n");
    let mut work = Workbench::new(&fixture, cx);
    work.show();
    work.click("stash-pop", 1);
    work.drain();
    work.read(|view| {
        let dialog = view.dialog.as_ref().unwrap();
        assert_eq!(dialog.title, "Stash has conflicts");
        assert_eq!(dialog.body, "cache.txt");
    });
    assert!(work.visual.debug_bounds("modal-panel").is_some());
    assert_eq!(fixture.open().stash_list().unwrap().len(), 1);
    assert_eq!(
        fixture.git(&["diff", "--name-only", "--diff-filter=U"]),
        "cache.txt"
    );
}

#[gpui::test]
fn double_click_on_a_stash_file_opens_a_revision_diff(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    create_stack(&fixture, true);
    let mut work = Workbench::new(&fixture, cx);
    work.show();
    for (selector, path, expected, removed) in [
        ("git-stash-file-cache.txt", "cache.txt", "stashed", Some(0)),
        ("git-stash-file-notes.txt", "notes.txt", "untracked", None),
    ] {
        work.click(selector, 2);
        work.read(|view| {
            let doc = view.documents.active().unwrap();
            assert_eq!(doc.path.file_name().unwrap(), path);
            let diff = doc.diff().unwrap();
            assert!(matches!(diff.base, DiffBase::Revisions(_)));
            let rows = diff.content.as_ref().unwrap().as_ref().unwrap();
            assert_eq!(rows.hunks, 1);
            let row = &rows.layout(DiffMode::SideBySide).rows[0];
            assert_eq!(row.left, removed);
            assert_eq!(rows.right.line(row.right.unwrap()), expected);
            if let Some(left) = row.left {
                assert_eq!(rows.left.line(left), "base");
            }
        });
    }
}

#[gpui::test]
fn untracked_stash_files_are_badged(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    create_stack(&fixture, true);
    let mut work = Workbench::new(&fixture, cx);
    work.show();
    let badge = work
        .visual
        .debug_bounds("git-stash-untracked")
        .unwrap()
        .center();
    assert!(
        work.visual
            .debug_bounds("git-stash-file-notes.txt")
            .unwrap()
            .contains(&badge)
    );
    assert!(
        !work
            .visual
            .debug_bounds("git-stash-file-cache.txt")
            .unwrap()
            .contains(&badge)
    );
}

#[gpui::test]
fn the_stash_list_paints_a_bounded_number_of_rows(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let mut work = Workbench::new(&fixture, cx);
    work.show();
    work.update(|view, _, cx| {
        view.git
            .stash
            .list
            .adopt((0..2_000).map(|i| entry(i, &i.to_string())).collect());
        cx.notify();
    });
    work.draw();
    let painted = (0..2_000)
        .filter(|index| {
            work.visual
                .debug_bounds(format!("git-stash-row-{index}").leak())
                .is_some()
        })
        .count();
    assert!(
        (1..=200).contains(&painted),
        "painted {painted} of 2000 stash rows"
    );
    eprintln!("Painted {painted} of 2000 stash rows");
}

#[gpui::test]
fn the_empty_stack_shows_no_stashes(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let mut work = Workbench::new(&fixture, cx);
    work.show();
    assert!(work.visual.debug_bounds("git-empty-No stashes").is_some());
}

#[gpui::test]
fn a_status_snapshot_reloads_the_visible_stash_stack(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.commit_file("cache.txt", "original\n");
    let mut work = Workbench::new(&fixture, cx);
    work.show();
    work.read(|view| assert!(view.git.stash.list.rows.is_empty()));
    fs::write(fixture.root.join("cache.txt"), "changed\n").unwrap();
    fixture.git(&["stash", "push", "-m", "Created outside Tempest"]);
    // Explicitly drive the worker without relying on FSEvents.
    work.read(Foundation::request_git_status);
    work.drain();
    work.read(|view| {
        assert_eq!(
            view.git.stash.list.rows[0].message,
            "Created outside Tempest"
        )
    });
    assert!(
        work.visual
            .debug_bounds("git-stash-file-cache.txt")
            .is_some()
    );
}

#[gpui::test]
fn a_write_during_the_stash_file_read_reloads_it(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    create_stack(&fixture, false);
    fs::write(fixture.root.join("cache.txt"), "other version\n").unwrap();
    fixture.git(&["stash", "push", "-m", "Second entry"]);
    fs::write(fixture.root.join("stage.txt"), "stage this\n").unwrap();
    let mut work = Workbench::new(&fixture, cx);
    work.show();
    let (started, reading) = mpsc::channel();
    let (finished, written) = mpsc::channel();
    work.update(|view, _, cx| {
        view.git.stash.before_file_read = Some(Box::new(move || {
            started.send(()).unwrap();
            written.recv_timeout(WAIT).unwrap();
        }));
        view.select_stash(1, cx);
        assert!(view.git.stash.file_read.is_some());
        assert!(view.git_write(
            "Stage",
            false,
            move |repo, _, _| {
                reading.recv_timeout(WAIT).unwrap();
                repo.stage(&[Path::new("stage.txt")])
            },
            |_, result, _| result.unwrap(),
        ));
        assert!(view.git_write(
            "Read index",
            false,
            move |repo, _, _| {
                // The real worker has already advanced the epoch of the first write.
                finished.send(()).unwrap();
                repo.status()
            },
            |_, result, _| {
                result.unwrap();
            },
        ));
    });
    work.draw();
    work.drain();
    work.read(|view| {
        let stash = &view.git.stash;
        assert!(stash.file_read.is_none());
        let (oid, files) = stash.list.changes.as_ref().unwrap();
        assert_eq!(*oid, stash.list.rows[1].oid);
        assert_eq!(files.as_ref().unwrap()[0].path, Path::new("cache.txt"));
    });
}

#[gpui::test]
fn a_symlinked_subfolder_project_shows_project_relative_paths(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let web = fixture.root.join("web");
    fs::create_dir(&web).unwrap();
    fixture.commit_file("web/cache.txt", "base\n");
    fs::write(web.join("cache.txt"), "stash\n").unwrap();
    fixture.git(&["stash", "push", "-m", "Inside project"]);
    let alias = fixture.root.with_file_name("web-alias");
    symlink(&web, &alias).unwrap();
    let mut work = Workbench::new(&fixture, cx);
    work.open_project(&fixture, &alias);
    work.show();
    assert!(
        work.visual
            .debug_bounds("git-stash-file-cache.txt")
            .is_some()
    );
    assert!(
        work.visual
            .debug_bounds("git-stash-file-web/cache.txt")
            .is_none()
    );
}

#[gpui::test]
fn a_subfolder_project_shows_paths_outside_it_worktree_relative(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let web = fixture.root.join("web");
    fs::create_dir(&web).unwrap();
    fs::create_dir(fixture.root.join("api")).unwrap();
    fixture.commit_file("web/cache.txt", "base\n");
    fixture.commit_file("api/handler.txt", "base\n");
    fs::write(web.join("cache.txt"), "stash\n").unwrap();
    fs::write(fixture.root.join("api/handler.txt"), "stash\n").unwrap();
    fixture.git(&["stash", "push", "-m", "Across the worktree"]);
    let mut work = Workbench::new(&fixture, cx);
    work.open_project(&fixture, &web);
    work.show();
    for selector in ["git-stash-file-cache.txt", "git-stash-file-api/handler.txt"] {
        assert!(work.visual.debug_bounds(selector).is_some(), "{selector}");
    }
}

#[gpui::test]
fn the_stash_scenes_reach_ready(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    create_stack(&fixture, true);
    fixture.trust(&fixture.root);
    let mut work = Workbench::new(&fixture, cx);
    for appearance in [Appearance::Dark, Appearance::Light] {
        work.visual
            .update(|_, cx| cx.set_global(ThemeAdapter::new(appearance)));
        for (kind, selector) in [
            (GitScene::StashList, "git-stash-untracked"),
            (GitScene::StashDialog, "stash-message"),
            (GitScene::StashDropConfirm, "modal-panel"),
        ] {
            work.update(|view, window, cx| {
                view.lsp_environment.path = fixture.path_env.clone();
                view.arrange_git_scene(kind, &fixture.root, &fixture.support, window, cx);
            });
            work.visual.run_until_parked();
            work.drain();
            for _ in 0..12 {
                work.update(|view, window, cx| {
                    view.advance_git_scene(kind, &fixture.root, window, cx)
                });
                work.draw();
                if work
                    .owner
                    .read_with(&work.visual, |view, _| view.git_scene_ready(kind))
                {
                    break;
                }
            }
            work.read(|view| {
                assert!(
                    view.git_scene_ready(kind),
                    "{kind:?} was not ready in {appearance:?}"
                )
            });
            assert!(
                work.visual.debug_bounds(selector).is_some(),
                "{selector} missing for {appearance:?}"
            );
            work.update(|view, _, cx| {
                if kind == GitScene::StashDropConfirm {
                    view.respond_dialog(Choice::Cancel, cx);
                }
            });
        }
    }
}

#[gpui::test]
fn creating_a_stash_saves_the_dirty_editor_contents(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.commit_file("cache.txt", "original\n");
    let path = fixture.root.join("cache.txt");
    let mut work = Workbench::new(&fixture, cx);
    work.update(|view, window, cx| {
        view.open_document(path.clone(), cx);
        view.focus_editor(window, cx);
    });
    work.draw();
    work.update(|view, window, cx| {
        view.replace_text_in_range(Some(0..8), "unsaved", window, cx);
    });
    assert_eq!(fs::read_to_string(&path).unwrap(), "original\n");
    work.open_dialog();
    work.click("stash-create", 1);
    work.drain();
    assert_eq!(fixture.git(&["stash", "list", "--format=%gd"]), "stash@{0}");
    assert_eq!(fixture.git(&["show", "stash@{0}:cache.txt"]), "unsaved");
    assert_eq!(fs::read_to_string(&path).unwrap(), "original\n");
}

fn stash_restore_during_save(cx: &mut TestAppContext, pop: bool) {
    let fixture = Fixture::new();
    create_stack(&fixture, false);
    fixture.commit_file("editor.txt", "original\n");
    let path = fixture.root.join("editor.txt");
    let mut work = Workbench::new(&fixture, cx);
    work.show();
    work.update(|view, window, cx| {
        view.open_document(path.clone(), cx);
        view.focus_editor(window, cx);
    });
    work.draw();
    work.update(|view, window, cx| {
        view.replace_text_in_range(Some(0..8), "unsaved", window, cx);
    });
    work.open_dialog();
    work.update(|view, window, cx| {
        // Keep save completion parked on the UI executor until the restore
        // handler has had a chance to run.
        let enter = gpui::KeyDownEvent {
            keystroke: gpui::Keystroke::parse("enter").unwrap(),
            is_held: false,
            prefer_character_input: false,
        };
        assert!(view.stash_dialog_key(&enter, window, cx));
        assert!(view.save_batch.is_some(), "stash save did not start");
        assert!(view.git.stash.list.selected().is_some());
        assert!(!view.git_write_pending(), "stash write already started");
        if pop {
            view.pop_stash(cx);
        } else {
            view.apply_stash(cx);
        }
        assert!(
            !view.git_write_pending(),
            "a restore started while Stash Changes was saving"
        );
    });
    work.draw();
    work.drain();
    assert_eq!(fixture.git(&["show", "stash@{0}:editor.txt"]), "unsaved");
    assert_eq!(fixture.git(&["show", "stash@{0}:cache.txt"]), "base");
}

#[gpui::test]
fn stash_apply_waits_for_the_pending_stash_save(cx: &mut TestAppContext) {
    stash_restore_during_save(cx, false);
}

#[gpui::test]
fn stash_pop_waits_for_the_pending_stash_save(cx: &mut TestAppContext) {
    stash_restore_during_save(cx, true);
}

struct DropHookGuard(PathBuf);

impl Drop for DropHookGuard {
    fn drop(&mut self) {
        if let Ok(contents) = fs::read_to_string(&self.0)
            && let Ok(pid) = contents.trim().parse::<libc::pid_t>()
            && pid > 1
        {
            // SAFETY: this PID was recorded by the fixture hook just before exec.
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
    }
}

#[gpui::test]
fn shutdown_reaps_a_held_stash_drop_within_the_exit_limit(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    create_stack(&fixture, false);
    let mut work = Workbench::new(&fixture, cx);
    work.show();
    let guard = DropHookGuard(fixture.root.join(".git/hooks/drop.pid"));
    let hook = fixture.held_hook(
        "reference-transaction",
        "[ \"$1\" = committed ] || exit 0\nprintf '%s\\n' \"$$\" > .git/hooks/drop.pid\n",
    );
    work.update(|view, _, cx| {
        view.request_drop_stash(cx);
        assert!(view.respond_drop_stash(Choice::DropStash, cx));
    });
    let socket = hook.wait_until_running();
    let exit = work.update(|view, _, _| view.shutdown_git().unwrap());
    crate::project_switch::block_on_exits([exit], crate::project_switch::EXIT_LIMIT);
    assert_hook_stopped(socket, "bounded Git shutdown");
    fs::remove_file(&guard.0).unwrap();
}

fn shutdown_during_stash_restore(cx: &mut TestAppContext, pop: bool) {
    let fixture = Fixture::new();
    create_stack(&fixture, false);
    let mut work = Workbench::new(&fixture, cx);
    work.show();
    let hook = fixture.sleeping_hook("fsmonitor");
    fixture.git(&["config", "core.fsmonitor", ".git/hooks/fsmonitor"]);
    work.update(|view, _, cx| {
        if pop {
            view.pop_stash(cx);
        } else {
            view.apply_stash(cx);
        }
    });
    let socket = hook.wait_until_running();
    let exit = work.update(|view, _, _| view.shutdown_git().unwrap());
    futures::executor::block_on(exit);
    assert_hook_stopped(socket, "Git shutdown");
    assert_eq!(fixture.open().stash_list().unwrap().len(), 1);
}

#[gpui::test]
fn shutdown_reaps_a_held_stash_apply(cx: &mut TestAppContext) {
    shutdown_during_stash_restore(cx, false);
}

#[gpui::test]
fn shutdown_reaps_a_held_stash_pop(cx: &mut TestAppContext) {
    shutdown_during_stash_restore(cx, true);
}

use super::*;
use crate::{
    actions,
    state::{
        dialog::Choice,
        lsp::tests::{Fixture, process_group_alive},
        theme::Appearance,
    },
    theme_adapter::ThemeAdapter,
};
use gpui::{AnyWindowHandle, MenuItem, TestAppContext, VisualTestContext, WindowHandle};
use std::{
    fs,
    panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
    time::{Duration, Instant},
};
use tempest_text::{EditCommand, EditKind};

#[derive(Default)]
struct Refreshes(usize);
impl gpui::Global for Refreshes {}

struct Workbench {
    _temp: tempfile::TempDir,
    old: PathBuf,
    new: PathBuf,
    directory: PathBuf,
    window: WindowHandle<Root>,
}

impl Workbench {
    fn new(cx: &mut TestAppContext) -> Self {
        cx.executor().allow_parking();
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let old = root.join("old");
        let new = root.join("new");
        let directory = root.join("support");
        fs::create_dir(&old).unwrap();
        fs::create_dir(&new).unwrap();
        tempest_project::TrustStore::load(&directory)
            .trust(&old)
            .unwrap();
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
            app.set_global(Refreshes::default());
            app.bind_keys(actions::key_bindings(app));
            install(
                directory.clone(),
                &old,
                |app| app.global_mut::<Refreshes>().0 += 1,
                app,
            );
        });
        let window = cx.add_window(|window, cx| {
            let view = build_root(
                window,
                cx,
                old.clone(),
                None,
                directory.clone(),
                Ok(Settings::default()),
            );
            window.set_window_title(&window_title(&old));
            window.activate_window();
            Root::new(view, window, cx)
        });
        cx.run_until_parked();
        Self {
            _temp: temp,
            old,
            new,
            directory,
            window,
        }
    }

    fn foundation(&self, cx: &mut TestAppContext) -> Entity<Foundation> {
        self.window.root(cx).unwrap().read_with(cx, |root, _| {
            root.view().clone().downcast::<Foundation>().unwrap()
        })
    }

    fn switch(&self, path: &Path, cx: &TestAppContext) {
        cx.update(|cx| {
            cx.dispatch_action(&OpenRecentProject { path: path.into() });
        });
    }

    fn draw(&self, cx: &mut TestAppContext) {
        AnyWindowHandle::from(self.window)
            .update(cx, |_, window, cx| window.draw(cx).clear(cx))
            .unwrap();
    }

    fn assert_project(&self, root: &Path, cx: &mut TestAppContext) {
        self.foundation(cx).read_with(cx, |view, _| {
            assert_eq!(view.project_root.as_deref(), Some(root));
        });
        let mut visual = VisualTestContext::from_window(self.window.into(), cx);
        assert_eq!(visual.window_title().unwrap(), window_title(root));
        cx.update(|cx| assert_eq!(cx.windows().len(), 1));
    }

    fn edit(&self, name: &str, cx: &mut TestAppContext) -> PathBuf {
        let path = self.old.join(name);
        fs::write(&path, "before").unwrap();
        let view = self.foundation(cx);
        view.update(cx, |view, cx| view.open_document(path.clone(), cx));
        cx.run_until_parked();
        view.update(cx, |view, cx| {
            view.edit(EditCommand::Insert("edited "), EditKind::Isolated, cx);
            assert!(view.documents.active().unwrap().dirty);
        });
        cx.run_until_parked();
        path
    }
}

#[gpui::test]
fn switching_without_a_saved_layout_keeps_plain_full_screen(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx);
    tempest_project::TrustStore::load(&workbench.directory)
        .trust(&workbench.new)
        .unwrap();
    let mut visual = VisualTestContext::from_window(workbench.window.into(), cx);
    let mut full_screen = || visual.update(|window, _| window.is_fullscreen());
    cx.dispatch_action(workbench.window.into(), actions::ToggleFullScreen);
    workbench.draw(cx);
    assert!(full_screen());

    workbench.switch(&workbench.new, cx);
    cx.run_until_parked();
    workbench.draw(cx);
    workbench.assert_project(&workbench.new, cx);
    let in_new_project = full_screen();

    if !in_new_project {
        cx.dispatch_action(workbench.window.into(), actions::ToggleFullScreen);
        workbench.draw(cx);
        assert!(full_screen());
    }
    cx.dispatch_action(workbench.window.into(), actions::CloseProject);
    cx.run_until_parked();
    workbench.draw(cx);
    workbench.foundation(cx).read_with(cx, |view, _| {
        assert!(view.welcome.is_some());
    });
    assert_eq!(
        [in_new_project, full_screen()],
        [true, true],
        "plain Full Screen should carry into a new project and Welcome"
    );
}

#[gpui::test]
fn switching_replaces_the_root_and_drops_the_old_foundation(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx);
    let path = workbench.old.join("old.txt");
    fs::write(&path, "old document").unwrap();
    let view = workbench.foundation(cx);
    view.update(cx, |view, cx| view.open_document(path, cx));
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, |view, _| view.documents.tabs.len()), 1);
    let weak = view.downgrade();
    drop(view);

    workbench.switch(&workbench.new, cx);
    cx.run_until_parked();
    workbench.draw(cx);
    cx.run_until_parked();
    assert!(weak.upgrade().is_none());
    workbench.assert_project(&workbench.new, cx);
}

#[gpui::test]
fn switching_drops_the_old_project_tree_and_its_watcher(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx);
    let view = workbench.foundation(cx);
    let old_tree = view.read_with(cx, |view, _| view.project.as_ref().unwrap().downgrade());
    drop(view);

    workbench.switch(&workbench.new, cx);
    cx.run_until_parked();
    workbench.draw(cx);
    cx.run_until_parked();
    workbench.assert_project(&workbench.new, cx);
    // The tree owns the project watcher; tree_refresh_tests proves a dropped tree stops it.
    assert!(
        old_tree.upgrade().is_none(),
        "the old project tree survived the switch"
    );
    workbench.foundation(cx).read_with(cx, |view, _| {
        assert_ne!(view.project.as_ref().unwrap().downgrade(), old_tree);
    });
}

#[gpui::test]
fn the_recent_project_action_is_available_and_reaches_the_window(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx);
    let MenuItem::Action { action, .. } = MenuItem::action(
        "Recent project",
        OpenRecentProject {
            path: workbench.new.clone(),
        },
    ) else {
        panic!("expected an action row");
    };

    cx.update(|cx| {
        assert!(cx.is_action_available(action.as_ref()));
        cx.dispatch_action(action.boxed_clone().as_ref());
    });
    cx.run_until_parked();
    workbench.assert_project(&workbench.new, cx);
}

#[gpui::test]
fn choosing_a_folder_switches_the_project(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx);
    cx.simulate_keystrokes(workbench.window.into(), "cmd-o");
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|options| {
        assert!(options.directories && !options.files && !options.multiple);
        Some(vec![workbench.new.clone()])
    });
    cx.run_until_parked();
    workbench.assert_project(&workbench.new, cx);
    workbench.foundation(cx).read_with(cx, |view, _| {
        assert!(view.documents.tabs.is_empty());
    });
    assert_eq!(
        Store::load(workbench.directory).paths(),
        [workbench.new, workbench.old]
    );
}

#[gpui::test]
fn cancelling_the_folder_chooser_changes_nothing(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx);
    let view = workbench.foundation(cx);
    cx.dispatch_action(workbench.window.into(), actions::OpenFolder);
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| None);
    cx.run_until_parked();
    assert_eq!(workbench.foundation(cx), view);
    assert_eq!(Store::load(workbench.directory).paths(), [workbench.old]);
}

#[gpui::test]
fn switching_to_the_same_root_does_nothing(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx);
    let view = workbench.foundation(cx);
    let alias = workbench.directory.join("alias");
    std::os::unix::fs::symlink(&workbench.old, &alias).unwrap();
    workbench.switch(&alias, cx);
    cx.run_until_parked();
    assert_eq!(workbench.foundation(cx), view);
    cx.update(|cx| assert_eq!(cx.global::<Refreshes>().0, 0));
}

#[gpui::test]
fn switching_with_dirty_tabs_asks_once_and_cancel_keeps_the_project(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx);
    workbench.edit("one.txt", cx);
    workbench.edit("two.txt", cx);
    workbench.switch(&workbench.new, cx);
    cx.run_until_parked();
    let view = workbench.foundation(cx);
    view.update(cx, |view, cx| {
        assert!(view.quit_dialog_visible());
        assert_eq!(view.dialog.as_ref().unwrap().body, Dialog::unsaved(2).body);
        assert_eq!(view.close_targets.as_ref().unwrap().len(), 2);
        assert_eq!(
            view.pending_project.as_ref(),
            Some(&SwitchTarget::Folder(workbench.new.clone()))
        );
        view.respond_dialog(Choice::Cancel, cx);
    });
    cx.run_until_parked();
    assert_eq!(workbench.foundation(cx), view);
    view.read_with(cx, |view, _| {
        assert!(view.dialog.is_none());
        assert!(view.pending_project.is_none());
        assert_eq!(view.documents.tabs.len(), 2);
        assert!(view.documents.tabs.iter().all(|tab| tab.dirty));
    });
    assert_eq!(Store::load(workbench.directory).paths(), [workbench.old]);
}

#[gpui::test]
fn save_all_then_switch_writes_the_files_first(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx);
    let first = workbench.edit("one.txt", cx);
    let second = workbench.edit("two.txt", cx);
    workbench.switch(&workbench.new, cx);
    cx.run_until_parked();
    workbench.foundation(cx).update(cx, |view, cx| {
        view.respond_dialog(Choice::SaveAll, cx);
    });
    workbench.draw(cx);
    workbench.assert_project(&workbench.old, cx);
    crate::run_tests::wait(cx, |cx| {
        workbench.foundation(cx).read_with(cx, |view, _| {
            view.project_root.as_deref() == Some(workbench.new.as_path())
        })
    });
    workbench.assert_project(&workbench.new, cx);
    for path in [first, second] {
        assert_eq!(fs::read_to_string(path).unwrap(), "edited before");
    }
}

#[gpui::test]
fn discard_switches_without_saving(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx);
    let path = workbench.edit("dirty.txt", cx);
    workbench.switch(&workbench.new, cx);
    cx.run_until_parked();
    workbench.foundation(cx).update(cx, |view, cx| {
        assert!(view.quit_dialog_visible());
        view.respond_dialog(Choice::DontSave, cx);
    });
    cx.run_until_parked();
    workbench.assert_project(&workbench.new, cx);
    assert_eq!(fs::read_to_string(path).unwrap(), "before");
}

#[gpui::test]
fn an_open_in_flight_cannot_land_in_the_new_project(cx: &mut TestAppContext) {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};

    let workbench = Workbench::new(cx);
    let fifo = workbench.old.join("delayed.txt");
    let name = CString::new(fifo.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    let old = workbench.foundation(cx);
    let weak = old.downgrade();
    old.update(cx, |view, cx| {
        view.open_document(fifo.clone(), cx);
        assert!(view.documents.active().unwrap().buffer.is_none());
    });
    drop(old);
    // Draw the production continuation before driving the queued document read.
    workbench.switch(&workbench.new, cx);
    workbench.draw(cx);
    workbench.draw(cx);
    workbench.assert_project(&workbench.new, cx);
    assert!(weak.upgrade().is_none());
    let writer = std::thread::spawn(move || fs::write(fifo, b"late old-project text").unwrap());
    cx.run_until_parked();
    writer.join().unwrap();
    workbench.foundation(cx).read_with(cx, |view, _| {
        assert!(view.documents.tabs.is_empty());
    });
}

#[gpui::test]
fn the_new_folder_gets_its_own_trust_prompt(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx);
    workbench.switch(&workbench.new, cx);
    cx.run_until_parked();
    let path = workbench.new.join("new.ts");
    fs::write(&path, "export const n = 1;").unwrap();
    let view = workbench.foundation(cx);
    view.update(cx, |view, cx| {
        view.lsp_environment.path = Default::default();
        view.open_document(path, cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        assert!(view.trust_dialog_visible());
        assert_eq!(view.server_trust(), None);
        assert!(view.documents_ready());
        assert!(view.lsp_session.is_none());
    });
}

#[gpui::test]
fn a_missing_recent_folder_shows_a_notice_and_is_removed(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx);
    cx.update(|cx| {
        cx.global_mut::<ProjectSwitch>()
            .recent
            .record(&workbench.new)
            .unwrap()
    });
    fs::remove_dir(&workbench.new).unwrap();
    workbench.switch(&workbench.new, cx);
    cx.run_until_parked();
    workbench.assert_project(&workbench.old, cx);
    workbench.foundation(cx).read_with(cx, |view, cx| {
        let notice = view.dialog.as_ref().unwrap();
        assert_eq!(notice.title, "Project folder is unavailable");
        assert_eq!(notice.body, workbench.new.display().to_string());
        assert_eq!(recent_projects(cx), [workbench.old.clone()]);
        assert_eq!(cx.global::<Refreshes>().0, 1);
    });
    assert_eq!(Store::load(workbench.directory).paths(), [workbench.old]);
}

#[gpui::test]
fn the_open_recent_binding_selects_the_first_inline_row(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx);
    cx.update(|app| {
        app.bind_keys([gpui::KeyBinding::new(
            "f19",
            actions::OpenRecent,
            Some("Tempest"),
        )]);
    });
    workbench.draw(cx);
    cx.simulate_keystrokes(workbench.window.into(), "f19");
    cx.run_until_parked();
    workbench.foundation(cx).read_with(cx, |view, _| {
        let menu = view
            .menu
            .as_ref()
            .expect("project menu opened by the binding");
        assert_eq!(menu.state.levels.len(), 1);
        assert_eq!(menu.state.levels[0].highlighted, Some(0));
        assert_eq!(
            menu.state.levels[0].rows[0].project_path.as_ref(),
            Some(&workbench.old)
        );
    });
}

#[gpui::test]
fn choosing_an_inline_recent_row_switches_the_project(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx);
    cx.update(|cx| {
        cx.global_mut::<ProjectSwitch>()
            .recent
            .record(&workbench.new)
            .unwrap()
    });
    cx.dispatch_action(workbench.window.into(), actions::ProjectMenu);
    workbench.foundation(cx).read_with(cx, |view, _| {
        let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
        let recent = rows.iter().filter(|row| row.project_path.is_some());
        assert_eq!(recent.clone().count(), 2);
        for (row, path) in recent.zip([&workbench.new, &workbench.old]) {
            assert!(row.enabled);
            assert_eq!(
                row.annotation,
                (*path == workbench.old).then_some("Current")
            );
            assert_eq!(row.title(), path.file_name().unwrap().to_str().unwrap());
            assert_eq!(
                row.parent_label.as_deref(),
                Some(path.parent().unwrap().to_str().unwrap())
            );
            assert_eq!(row.project_path.as_ref(), Some(path));
        }
    });
    cx.simulate_keystrokes(workbench.window.into(), "down enter");
    cx.run_until_parked();
    workbench.assert_project(&workbench.new, cx);
}

fn wait_for(cx: &TestAppContext, check: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        cx.run_until_parked();
        if check() {
            return;
        }
        assert!(Instant::now() < deadline, "language server did not settle");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn with_server(
    cx: &mut TestAppContext,
    delayed_shutdown: bool,
    run: impl FnOnce(&Workbench, &Fixture, &mut TestAppContext),
) {
    let workbench = Workbench::new(cx);
    let fixture = Fixture::new(false);
    if delayed_shutdown {
        let script = fs::read_to_string(&fixture.server).unwrap().replace(
            "if method == 'shutdown': ",
            "if method == 'shutdown': __import__('time').sleep(0.5); ",
        );
        fs::write(&fixture.server, script).unwrap();
    }
    let result = catch_unwind(AssertUnwindSafe(|| {
        let path = workbench.old.join("server.ts");
        fs::write(&path, "export const n = 1;").unwrap();
        let view = workbench.foundation(cx);
        view.update(cx, |view, cx| {
            view.lsp_environment = fixture.environment.clone();
            view.open_document(path, cx);
        });
        wait_for(cx, || {
            view.read_with(cx, |view, _| view.language_server_ready())
        });
        assert_eq!(fixture.pids().len(), 1);
        assert!(process_group_alive(fixture.pids()[0]));
        drop(view);
        run(&workbench, &fixture, cx);
    }));
    cx.quit();
    let live: Vec<_> = fixture
        .pids()
        .into_iter()
        .filter(|&pid| process_group_alive(pid))
        .collect();
    for &pid in &live {
        unsafe { libc::killpg(pid, libc::SIGKILL) };
    }
    wait_for(cx, || {
        fixture
            .pids()
            .into_iter()
            .all(|pid| !process_group_alive(pid))
    });
    assert!(live.is_empty(), "process groups survived quit: {live:?}");
    if let Err(panic) = result {
        resume_unwind(panic);
    }
}

#[gpui::test]
fn switching_shuts_the_old_language_server_down(cx: &mut TestAppContext) {
    with_server(cx, false, |workbench, fixture, cx| {
        let pid = fixture.pids()[0];
        workbench.switch(&workbench.new, cx);
        cx.run_until_parked();
        workbench.assert_project(&workbench.new, cx);
        wait_for(cx, || !process_group_alive(pid));
        assert!(fixture.messages().iter().any(|m| m["method"] == "shutdown"));
    });
}

#[gpui::test]
fn quitting_immediately_after_a_switch_waits_for_the_old_language_server(cx: &mut TestAppContext) {
    with_server(cx, true, |workbench, fixture, cx| {
        let pid = fixture.pids()[0];
        workbench.switch(&workbench.new, cx);
        workbench.draw(cx);
        workbench.assert_project(&workbench.new, cx);
        assert!(process_group_alive(pid));
        cx.quit();
        assert!(!process_group_alive(pid));
        assert!(fixture.messages().iter().any(|m| m["method"] == "exit"));
    });
}

#[gpui::test]
fn quit_awaits_language_server_shutdown_past_the_process_exit_limit(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let ready = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let result = ready.clone();
    cx.update(|app| {
        super::install(temp.path().to_path_buf(), temp.path(), |_| {}, app);
        let (send, receive) = futures::channel::oneshot::channel();
        std::thread::spawn(move || {
            std::thread::sleep(super::EXIT_LIMIT + std::time::Duration::from_millis(200));
            let _ = send.send(());
        });
        drop(super::track(
            futures::FutureExt::shared(futures::FutureExt::boxed(async move {
                receive.await.unwrap();
                result.store(true, std::sync::atomic::Ordering::SeqCst);
            })),
            app,
        ));
    });
    cx.quit();
    assert!(
        ready.load(std::sync::atomic::Ordering::SeqCst),
        "quit cut off a language-server shutdown after three seconds"
    );
}

fn switched_server_pid(old: libc::pid_t, pids: &[libc::pid_t]) -> libc::pid_t {
    assert_eq!(pids.len(), 2);
    assert!(
        pids.contains(&old),
        "missing the original server's launch record"
    );
    pids.iter()
        .copied()
        .find(|&pid| pid != old)
        .expect("missing the new server's launch record")
}

#[test]
fn switched_server_pid_does_not_depend_on_record_order() {
    assert_eq!(switched_server_pid(42, &[42, 43]), 43);
    assert_eq!(switched_server_pid(42, &[43, 42]), 43);
}

#[gpui::test]
fn quitting_after_a_switch_shuts_the_new_language_server_down(cx: &mut TestAppContext) {
    with_server(cx, false, |workbench, fixture, cx| {
        let old = fixture.pids()[0];
        workbench.switch(&workbench.new, cx);
        cx.run_until_parked();
        workbench.assert_project(&workbench.new, cx);
        let path = workbench.new.join("new-server.ts");
        fs::write(&path, "export const n = 2;").unwrap();
        let view = workbench.foundation(cx);
        view.update(cx, |view, cx| {
            view.lsp_environment = fixture.environment.clone();
            view.answer_folder_trust(true, cx);
            view.open_document(path, cx);
        });
        wait_for(cx, || {
            view.read_with(cx, |view, _| view.language_server_ready())
        });
        let pids = fixture.pids();
        let new = switched_server_pid(old, &pids);
        assert!(process_group_alive(new));
        cx.dispatch_action(workbench.window.into(), actions::Quit);
        assert!(view.read_with(cx, |view, _| view.quit_started));
        wait_for(cx, || pids.iter().all(|&pid| !process_group_alive(pid)));
    });
}

#[gpui::test]
fn both_project_switch_actions_require_an_idle_close_flow(cx: &mut TestAppContext) {
    use crate::state::documents::{SaveBatch, SavePurpose};

    let workbench = Workbench::new(cx);
    workbench.foundation(cx).update(cx, |view, cx| {
        let enabled = |view: &Foundation| {
            [ActionId::OpenFolder, ActionId::OpenRecent]
                .map(|action| view.can_switch_project(action.spec(), cx))
        };
        assert_eq!(enabled(view), [true, true]);
        view.dialog = Some(Dialog::notice("Notice".into(), String::new()));
        let dialog = enabled(view);
        view.dialog = None;
        view.save_batch = Some(SaveBatch {
            pending: Default::default(),
            purpose: SavePurpose::KeepOpen,
        });
        let batch = enabled(view);
        view.save_batch = None;
        view.close_targets = Some(Vec::new());
        let closing = enabled(view);
        view.close_targets = None;
        view.quit_started = true;
        let quitting = enabled(view);
        view.quit_started = false;
        assert_eq!([dialog, batch, closing, quitting], [[false, false]; 4]);
    });
}

#[gpui::test]
fn standalone_save_conflict_cancels_pending_switch_and_close_targets(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx);
    let path = workbench.edit("save.txt", cx);
    workbench.edit("other.txt", cx);
    let owner = workbench.foundation(cx);
    fs::remove_file(&path).unwrap();
    workbench
        .window
        .update(cx, |_, window, cx| {
            owner.update(cx, |view, cx| {
                let saved = view.documents.tabs[0].id;
                assert!(view.start_save(saved, false, false, cx));
                view.request_project_switch(workbench.new.clone(), window, cx);
                assert!(view.quit_dialog_visible());
                assert!(view.close_targets.is_some());
            });
        })
        .unwrap();
    cx.run_until_parked();
    owner.update(cx, |view, cx| {
        assert!(view.save_conflict_visible());
        assert!(
            view.close_targets.is_none(),
            "save conflict left orphaned close targets"
        );
        assert!(view.pending_project.is_none());
        view.respond_dialog(Choice::Cancel, cx);
    });
    workbench.switch(&workbench.new, cx);
    cx.run_until_parked();
    owner.read_with(cx, |view, _| {
        assert!(view.quit_dialog_visible());
        assert_eq!(
            view.pending_project.as_ref(),
            Some(&SwitchTarget::Folder(workbench.new.clone()))
        );
    });
}

#[gpui::test]
fn picker_restart_tracks_the_replaced_live_server_for_quit(cx: &mut TestAppContext) {
    with_server(cx, false, |workbench, fixture, cx| {
        let owner = workbench.foundation(cx);
        let old = fixture.pids()[0];
        let tracked = owner.update(cx, |view, cx| {
            view.choose_typescript_version("node_modules/typescript/lib", cx);
            assert!(view.lsp_restart_running);
            assert!(process_group_alive(old));
            cx.global::<ProjectSwitch>().shutdowns.len()
        });
        cx.quit();
        // Let even the old detached implementation clean up before asserting the guard.
        wait_for(cx, || !process_group_alive(old));
        assert_eq!(tracked, 1, "quit cannot join the replaced server");
    });
}

#[gpui::test]
fn the_project_menu_lists_ten_recent_projects_inline(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx);
    cx.update(|app| {
        let recent = &mut app.global_mut::<ProjectSwitch>().recent;
        for index in 0..14 {
            recent
                .record(&workbench.old.with_file_name(format!("project-{index}")))
                .unwrap();
        }
        recent.record(&workbench.old).unwrap();
    });
    cx.dispatch_action(workbench.window.into(), actions::ProjectMenu);
    workbench.foundation(cx).read_with(cx, |view, _| {
        let menu = view.menu.as_ref().unwrap();
        assert_eq!(menu.state.levels.len(), 1);
        let rows = &menu.state.levels[0].rows;
        assert_eq!(rows[0].project_path.as_ref(), Some(&workbench.old));
        assert_eq!(rows[0].annotation, Some("Current"));
        let paths = rows.iter().filter_map(|row| row.project_path.as_deref());
        let expected = std::iter::once(workbench.old.clone())
            .chain(
                (5..14)
                    .rev()
                    .map(|i| workbench.old.with_file_name(format!("project-{i}"))),
            )
            .collect::<Vec<_>>();
        assert!(paths.eq(expected.iter().map(PathBuf::as_path)));
        assert!(rows.iter().all(|row| !row.has_submenu()));
        assert_eq!(
            rows.iter().filter_map(|row| row.action).collect::<Vec<_>>(),
            [
                ActionId::OpenFolder,
                ActionId::CloneRepository,
                ActionId::CloseProject,
                ActionId::RevealInFinder,
                ActionId::CopyPath
            ]
        );
    });
}

#[gpui::test]
fn switching_from_the_project_menu_reaps_running_children(cx: &mut TestAppContext) {
    use crate::run_tests::{Fixture, IGNORE_TERM, wait};
    let fixture = Fixture::new(cx, true);
    fixture.manager(IGNORE_TERM);
    fixture.start("build", cx).unwrap();
    let process = fixture.wait_for_job("build", 0, cx);
    cx.update(|cx| {
        cx.global_mut::<ProjectSwitch>()
            .recent
            .record(&fixture.next)
            .unwrap()
    });
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    visual.dispatch_action(actions::ProjectMenu);
    visual.run_until_parked();
    let position = visual.debug_bounds("menu-row-0-0").unwrap().center();
    visual.simulate_mouse_down(
        position,
        gpui::MouseButton::Left,
        gpui::Modifiers::default(),
    );
    visual.simulate_mouse_up(
        position,
        gpui::MouseButton::Left,
        gpui::Modifiers::default(),
    );
    wait(cx, |cx| {
        fixture.view(cx).read_with(cx, |view, _| {
            view.project_root.as_ref() == Some(&fixture.next)
        })
    });
    process.assert_stopped();
}

fn assert_welcome(window: WindowHandle<Root>, cx: &mut TestAppContext) {
    let root = window.root(cx).unwrap();
    let view = root.read_with(cx, |root, _| {
        root.view().clone().downcast::<Foundation>().unwrap()
    });
    view.read_with(cx, |view, app| {
        assert!(view.welcome_visible());
        assert!(view.project.is_none());
        assert!(view.dock_persistence.is_none());
        assert_eq!(app.windows().len(), 1);
    });
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    assert_eq!(visual.window_title().as_deref(), Some("Tempest"));
    assert!(visual.debug_bounds("welcome").is_some());
}

#[gpui::test]
fn closing_a_project_shuts_down_its_language_server(cx: &mut TestAppContext) {
    with_server(cx, false, |workbench, fixture, cx| {
        let pid = fixture.pids()[0];
        cx.dispatch_action(workbench.window.into(), actions::CloseProject);
        cx.run_until_parked();
        assert_welcome(workbench.window, cx);
        wait_for(cx, || !process_group_alive(pid));
        assert!(
            fixture
                .messages()
                .iter()
                .any(|message| message["method"] == "exit")
        );
    });
}

struct ChildProcess(libc::pid_t);

impl ChildProcess {
    fn wait_for_marker(path: &Path, cx: &TestAppContext) -> Self {
        wait_for(cx, || path.is_file());
        let pid = fs::read_to_string(path).unwrap().trim().parse().unwrap();
        assert!(pid > 1);
        let process = Self(pid);
        assert!(process.alive());
        process
    }

    fn alive(&self) -> bool {
        unsafe { libc::kill(self.0, 0) == 0 }
    }
}

impl Drop for ChildProcess {
    fn drop(&mut self) {
        if self.alive() {
            unsafe { libc::kill(self.0, libc::SIGKILL) };
        }
    }
}

fn executable(path: &Path, script: &str) {
    use std::os::unix::fs::PermissionsExt;
    fs::write(path, script).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[gpui::test]
fn closing_a_project_waits_for_run_terminal_debug_and_test_children(cx: &mut TestAppContext) {
    use crate::run_tests::{IGNORE_TERM, wait};

    let fixture = crate::debug_tests::node_fixture(cx, true);
    fixture.manager(IGNORE_TERM);
    fixture.start("build", cx).unwrap();
    let run = fixture.wait_for_job("build", 0, cx);
    let owner = fixture.view(cx);

    owner.update(cx, |view, _| {
        view.terminal_environment.shell = "/bin/sh".into();
        view.terminal_environment.args = vec![
            "-c".into(),
            "printf '%s\\n' \"$$\" > terminal.tmp; /bin/mv terminal.tmp terminal.pid; exec /bin/sleep 60".into(),
        ];
    });
    cx.dispatch_action(fixture.window.into(), actions::Terminal);
    let terminal = ChildProcess::wait_for_marker(&fixture.project.join("terminal.pid"), cx);

    let test_bin = fixture.project.join("node_modules/.bin");
    fs::create_dir_all(&test_bin).unwrap();
    std::os::unix::fs::symlink("/bin/sh", test_bin.join("node")).unwrap();
    executable(
        &test_bin.join("jest"),
        "#!/bin/sh\nprintf '%s\\n' \"$$\" > test.tmp\n/bin/mv test.tmp test.pid\nexec /bin/sleep 60\n",
    );
    fs::write(
        fixture.project.join("package.json"),
        r#"{"devDependencies":{"jest":"30.5.2"}}"#,
    )
    .unwrap();
    let test_file = fixture.project.join("example.test.js");
    fs::write(&test_file, "test('example', () => {});").unwrap();
    owner.update(cx, |view, cx| view.open_document(test_file.clone(), cx));
    cx.run_until_parked();
    owner.update(cx, |view, cx| {
        view.run_environment = Some(test_bin.into());
        view.tests.spawn_worker = true;
        view.run_tests(tempest_test::Scope::File(test_file), cx)
            .unwrap();
    });
    let test = ChildProcess::wait_for_marker(&fixture.project.join("test.pid"), cx);

    let adapter = fixture.project.join("debug-adapter");
    fs::create_dir_all(adapter.join("src")).unwrap();
    fs::write(adapter.join("src/dapDebugServer.js"), "").unwrap();
    executable(
        &adapter.join("node"),
        "#!/bin/sh\nprintf '%s\\n' \"$$\" > debug.tmp\n/bin/mv debug.tmp debug.pid\nexec /bin/sleep 60\n",
    );
    owner.update(cx, |view, _| {
        view.debug.spawn_worker = true;
        view.debug.adapter_env = Some(adapter.clone().into());
        view.run_environment = Some(adapter.into());
    });
    crate::debug_tests::launch(&fixture, cx);
    let debug = ChildProcess::wait_for_marker(&fixture.project.join("debug.pid"), cx);

    cx.dispatch_action(fixture.window.into(), actions::CloseProject);
    assert!(owner.read_with(cx, |view, _| view.project_switch_waiting));
    wait(cx, |cx| {
        fixture
            .view(cx)
            .read_with(cx, |view, _| view.welcome_visible())
    });
    assert_welcome(fixture.window, cx);
    assert!(run.stopped());
    assert!(!terminal.alive(), "terminal survived the project close");
    assert!(!test.alive(), "test runner survived the project close");
    assert!(!debug.alive(), "debug adapter survived the project close");
}

#[test]
fn closing_a_project_gives_up_on_a_stuck_child_after_the_exit_limit() {
    let started = Instant::now();
    let exit = bounded_exit(futures::future::pending().boxed());
    futures::executor::block_on(exit);
    assert!(started.elapsed() >= EXIT_LIMIT);
}

#[gpui::test]
fn close_project_prompts_for_dirty_tabs_and_cancel_keeps_the_project(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx);
    let path = workbench.edit("dirty.txt", cx);
    cx.dispatch_action(workbench.window.into(), actions::CloseProject);
    let view = workbench.foundation(cx);
    view.update(cx, |view, cx| {
        assert!(view.quit_dialog_visible());
        assert_eq!(view.pending_project, Some(SwitchTarget::Welcome));
        view.respond_dialog(Choice::Cancel, cx);
    });
    cx.run_until_parked();
    workbench.assert_project(&workbench.old, cx);
    view.read_with(cx, |view, _| {
        assert!(view.pending_project.is_none());
        assert!(view.documents.active().unwrap().dirty);
    });
    cx.dispatch_action(workbench.window.into(), actions::CloseProject);
    view.update(cx, |view, cx| view.respond_dialog(Choice::DontSave, cx));
    cx.run_until_parked();
    assert_welcome(workbench.window, cx);
    assert_eq!(fs::read_to_string(path).unwrap(), "before");
}

#[gpui::test]
fn close_project_is_disabled_on_the_welcome_screen(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx);
    cx.dispatch_action(workbench.window.into(), actions::CloseProject);
    cx.run_until_parked();
    let view = workbench.foundation(cx);
    view.read_with(cx, |view, cx| {
        assert!(!view.can_switch_project(ActionId::CloseProject.spec(), cx));
        assert!(
            !ActionId::CloseProject
                .spec()
                .enabled(&view.action_context(), true)
        );
    });
    cx.dispatch_action(workbench.window.into(), actions::CloseProject);
    assert_eq!(workbench.foundation(cx), view);
}

#[gpui::test]
fn closing_a_project_flushes_its_layout(cx: &mut TestAppContext) {
    use crate::state::dock_layout::LayoutWriter;

    let workbench = Workbench::new(cx);
    let view = workbench.foundation(cx);
    let defaults = view.read_with(cx, |view, _| view.dock_layout());
    cx.dispatch_action(workbench.window.into(), actions::Run);
    let expected = view.read_with(cx, |view, _| view.dock_layout());
    assert_ne!(expected, defaults);
    let load = || LayoutWriter::load(&workbench.directory, &workbench.old, defaults.clone()).1;
    assert_eq!(load(), None);
    cx.dispatch_action(workbench.window.into(), actions::CloseProject);
    cx.run_until_parked();
    assert_welcome(workbench.window, cx);
    assert_eq!(load(), Some(expected));
}

#[gpui::test]
fn close_window_on_the_welcome_screen_quits(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx);
    cx.dispatch_action(workbench.window.into(), actions::CloseProject);
    cx.run_until_parked();
    let view = workbench.foundation(cx);
    assert_welcome(workbench.window, cx);
    let mut visual = VisualTestContext::from_window(workbench.window.into(), cx);
    visual.simulate_close();
    assert!(view.read_with(cx, |view, _| view.quit_started));
}

#[gpui::test]
fn the_project_menu_closes_the_project(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx);
    let mut visual = VisualTestContext::from_window(workbench.window.into(), cx);
    visual.dispatch_action(actions::ProjectMenu);
    visual.run_until_parked();
    let position = visual.debug_bounds("menu-row-0-4").unwrap().center();
    crate::git_gutter_tests::click(&mut visual, position);
    visual.run_until_parked();
    assert_welcome(workbench.window, cx);
}

#[gpui::test]
fn the_palette_closes_the_project(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx);
    let mut visual = VisualTestContext::from_window(workbench.window.into(), cx);
    visual.dispatch_action(actions::CommandPalette);
    visual.run_until_parked();
    visual.simulate_input("Close Project");
    visual.run_until_parked();
    visual.simulate_keystrokes("enter");
    visual.run_until_parked();
    visual.update(|window, app| window.simulate_next_frame(app));
    visual.run_until_parked();
    assert_welcome(workbench.window, cx);
}

#[gpui::test]
fn first_visit_persists_the_inherited_layout_without_an_edit(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx);
    cx.simulate_keystrokes(workbench.window.into(), "cmd-4");
    let inherited = workbench
        .foundation(cx)
        .read_with(cx, |view, _| view.dock_layout());
    workbench.switch(&workbench.new, cx);
    cx.run_until_parked();
    workbench.assert_project(&workbench.new, cx);
    workbench
        .foundation(cx)
        .read_with(cx, |view, _| assert_eq!(view.dock_layout(), inherited));
    cx.quit();

    let path = workbench.directory.join("layout/v1").join(format!(
        "{}.json",
        tempest_project::path_key(&workbench.new)
    ));
    let layout: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert_eq!(layout["docks"]["bottom"]["active"], "run");
    assert_eq!(layout["docks"]["bottom"]["visible"], true);
}

#[gpui::test]
fn choosing_a_folder_supersedes_an_external_open_queued_during_the_prompt(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx);
    let external = workbench.new.with_file_name("external");
    fs::create_dir(&external).unwrap();
    tempest_project::TrustStore::load(&workbench.directory)
        .trust(&workbench.new)
        .unwrap();

    cx.dispatch_action(workbench.window.into(), actions::OpenFolder);
    assert!(cx.did_prompt_for_paths());
    let view = workbench.foundation(cx);
    workbench
        .window
        .update(cx, |_, window, cx| {
            view.update(cx, |view, cx| {
                view.request_opened_folder(external.clone(), window, cx);
                assert_eq!(view.pending_opened_folder.as_ref(), Some(&external));
            });
        })
        .unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![workbench.new.clone()]));
    cx.run_until_parked();
    workbench.draw(cx);
    cx.run_until_parked();

    workbench.assert_project(&workbench.new, cx);
    assert_eq!(
        Store::load(workbench.directory).paths(),
        [workbench.new, workbench.old]
    );
}

#[gpui::test]
fn closing_a_project_supersedes_an_external_open_queued_during_about(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx);
    let view = workbench.foundation(cx);
    cx.dispatch_action(workbench.window.into(), actions::About);
    workbench
        .window
        .update(cx, |_, window, cx| {
            view.update(cx, |view, cx| {
                assert!(view.about_dialog_visible());
                view.request_opened_folder(workbench.new.clone(), window, cx);
                assert_eq!(view.pending_opened_folder.as_ref(), Some(&workbench.new));
                view.dismiss_about(cx);
                view.request_close_project(window, cx);
            });
        })
        .unwrap();
    cx.run_until_parked();
    workbench.draw(cx);
    cx.run_until_parked();

    assert_welcome(workbench.window, cx);
    assert_eq!(Store::load(workbench.directory).paths(), [workbench.old]);
}

#[gpui::test]
fn switching_project_cancels_git_reads(cx: &mut TestAppContext) {
    use crate::run_tests::wait;
    use std::sync::mpsc;

    let workbench = Workbench::new(cx);
    tempest_git::fixture::git(&workbench.old, &["init", "-b", "main"]).unwrap();
    let view = workbench.foundation(cx);
    view.update(cx, |view, cx| view.detect_repository(cx));
    cx.run_until_parked();
    view.read_with(cx, |view, _| view.git.session.as_ref().unwrap().drain());
    cx.run_until_parked();

    let (report, cancelled) = mpsc::channel();
    let read = view.update(cx, |view, cx| {
        view.git_read_cancellable(
            move |_, cancel| report.send(cancel.is_cancelled()).unwrap(),
            |_, _, _| {},
            cx,
        )
        .unwrap()
    });
    workbench.switch(&workbench.new, cx);
    workbench.draw(cx);
    assert!(read.is_cancelled());
    drop(view);
    wait(cx, |cx| {
        workbench.foundation(cx).read_with(cx, |view, _| {
            view.project_root.as_deref() == Some(workbench.new.as_path())
        })
    });
    assert!(cancelled.try_recv().unwrap());
    workbench.assert_project(&workbench.new, cx);
}

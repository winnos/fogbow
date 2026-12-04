use std::{fs, path::Path, time::Duration};

use gpui::{MouseButton, MouseDownEvent, MouseUpEvent, TestAppContext};
use tempest_project::{ChangeKind, ProjectChange, ProjectEvent};
use tempest_scopes::{BuiltIn, CONFIG_PATH, Scope, ScopeFile, ScopeRef, save_scopes};

use crate::{
    actions,
    bookmarks_tests::Workbench,
    git::GitSession,
    git_gutter_tests::click,
    git_test_support::Fixture,
    state::{
        dock::{Side, ToolWindowId},
        todo::Row,
    },
};

fn show(work: &mut Workbench) {
    work.update(|_, window, cx| window.dispatch_action(Box::new(actions::TodoWindow), cx));
    assert!(work.visual.debug_bounds("dock-tab-todo").is_some());
    assert!(work.visual.debug_bounds("stripe-todo").is_some());
    work.read(|view, _| {
        assert_eq!(view.dock.side_of(ToolWindowId::Todo), Side::Bottom);
        assert!(view.tool_window_focused(ToolWindowId::Todo));
    });
}

fn indexed(work: &Workbench) -> Vec<(String, String)> {
    work.read(|view, _| {
        view.todo_window
            .snapshot
            .values()
            .flatten()
            .map(|item| (item.path.to_str().unwrap().to_owned(), item.text.clone()))
            .collect()
    })
}

fn watch(work: &mut Workbench, event: ProjectEvent) {
    work.update(|view, _, cx| {
        view.project.as_ref().unwrap().update(cx, |tree, cx| {
            tree.handle_watch_event(Ok(event), cx);
        });
    });
}

fn finish_debounce(work: &mut Workbench) {
    work.visual
        .executor()
        .advance_clock(Duration::from_millis(300));
    work.update(|_, _, _| {});
}

fn change(path: &str, kind: ChangeKind) -> ProjectEvent {
    ProjectEvent::Changes(vec![ProjectChange {
        path: path.into(),
        kind,
    }])
}

#[gpui::test]
fn todo_window_is_lazy_and_enter_opens_the_marker(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    let path = work.root.join("a.ts");
    let source = "export const a = 1;\n  // TODO first\n";
    fs::write(&path, source).unwrap();
    watch(&mut work, change("a.ts", ChangeKind::Changed));
    finish_debounce(&mut work);
    work.read(|view, _| assert!(!view.todo_window.started));
    assert!(indexed(&work).is_empty());

    show(&mut work);
    assert_eq!(indexed(&work), [("a.ts".into(), "TODO first".into())]);
    assert!(work.visual.debug_bounds("todo-list").is_some());
    work.keys("down down enter");
    work.read(|view, _| {
        let doc = view.documents.active().unwrap();
        assert!(doc.matches_file_path(&path.canonicalize().unwrap()));
        assert_eq!(
            doc.selections.selections[0].head,
            source.find("TODO").unwrap()
        );
        assert!(view.editor_focused());
    });
}

#[gpui::test]
fn todo_window_current_file_tracks_the_editor_and_double_click_navigates(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    let first = work.root.join("a.ts");
    let second = work.root.join("b.ts");
    fs::write(&first, "// TODO first").unwrap();
    fs::write(&second, "\n  // FIXME second").unwrap();
    work.open(&first);
    show(&mut work);
    let tab = work
        .visual
        .debug_bounds("todo-current-file")
        .unwrap()
        .center();
    click(&mut work.visual, tab);
    work.open(&second);
    work.read(|view, _| {
        assert_eq!(
            view.todo_window.scope,
            ScopeRef::BuiltIn(BuiltIn::CurrentFile)
        );
        let tree = &view.todo_window.model.tree;
        assert_eq!(tree.len(), 2);
        assert!(matches!(tree.get(&tree.rows()[1].key), Some(Row::Hit(item))
            if item.path == Path::new("b.ts")));
    });

    let position = work.visual.debug_bounds("todo-row-1").unwrap().center();
    work.visual.simulate_event(MouseDownEvent {
        button: MouseButton::Left,
        position,
        modifiers: Default::default(),
        click_count: 2,
        first_mouse: false,
    });
    work.visual.simulate_event(MouseUpEvent {
        button: MouseButton::Left,
        position,
        modifiers: Default::default(),
        click_count: 2,
    });
    work.update(|_, _, _| {});
    work.read(|view, _| {
        assert!(view.editor_focused());
        assert_eq!(
            view.documents.active().unwrap().selections.selections[0].head,
            6
        );
    });
}

#[cfg(unix)]
#[gpui::test]
fn todo_window_scans_and_saves_through_a_symlinked_root_without_a_watch_event(
    cx: &mut TestAppContext,
) {
    let mut work = Workbench::new(cx);
    let real = work.root.join("real");
    let link = work.root.join("link");
    fs::create_dir(&real).unwrap();
    fs::write(real.join("a.ts"), "// TODO previous\n").unwrap();
    fs::write(real.join("b.ts"), "// FIXME unchanged\n").unwrap();
    fs::write(real.join(".gitignore"), "ignored.ts\n").unwrap();
    fs::write(real.join("ignored.ts"), "// TODO ignored\n").unwrap();
    std::os::unix::fs::symlink(&real, &link).unwrap();
    work.update(|view, _, cx| view.open_project(link.clone(), cx));
    work.open(&link.join("a.ts"));
    show(&mut work);
    assert_eq!(
        indexed(&work),
        [
            ("a.ts".into(), "TODO previous".into()),
            ("b.ts".into(), "FIXME unchanged".into()),
        ]
    );
    fs::write(real.join("b.ts"), "// FIXME external update\n").unwrap();
    work.update(|view, window, cx| view.focus_editor(window, cx));
    work.keys("cmd-up cmd-right space n e w cmd-s");
    assert_eq!(
        fs::read_to_string(real.join("a.ts")).unwrap(),
        "// TODO previous new\n"
    );
    assert_eq!(
        indexed(&work),
        [
            ("a.ts".into(), "TODO previous new".into()),
            ("b.ts".into(), "FIXME unchanged".into()),
        ]
    );
    work.open(&link.join("ignored.ts"));
    work.keys("cmd-up cmd-right space n e w cmd-s");
    assert_eq!(
        fs::read_to_string(real.join("ignored.ts")).unwrap(),
        "// TODO ignored new\n"
    );
    assert_eq!(indexed(&work).len(), 2);
}

#[gpui::test]
fn todo_window_coalesces_watcher_changes_and_rebuilds_on_rescan(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    fs::write(work.root.join("a.ts"), "// TODO first").unwrap();
    show(&mut work);
    fs::remove_file(work.root.join("a.ts")).unwrap();
    fs::write(work.root.join("b.ts"), "// FIXME second").unwrap();
    watch(&mut work, change("a.ts", ChangeKind::Removed));
    watch(&mut work, change("b.ts", ChangeKind::Changed));
    assert_eq!(indexed(&work), [("a.ts".into(), "TODO first".into())]);
    finish_debounce(&mut work);
    assert_eq!(indexed(&work), [("b.ts".into(), "FIXME second".into())]);

    fs::rename(work.root.join("b.ts"), work.root.join("c.ts")).unwrap();
    watch(&mut work, ProjectEvent::Rescan);
    finish_debounce(&mut work);
    assert_eq!(indexed(&work), [("c.ts".into(), "FIXME second".into())]);
}

#[gpui::test]
fn todo_window_rescans_when_the_project_watcher_becomes_ready(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    let path = work.root.join("a.ts");
    fs::write(&path, "export const a = 1;").unwrap();
    show(&mut work);
    work.read(|view, _| assert!(view.todo_window.settled()));
    assert!(indexed(&work).is_empty());

    fs::write(&path, "// TODO written before the watcher was ready").unwrap();
    watch(&mut work, ProjectEvent::Changes(Vec::new()));
    finish_debounce(&mut work);
    assert_eq!(
        indexed(&work),
        [(
            "a.ts".into(),
            "TODO written before the watcher was ready".into()
        )]
    );
}

#[gpui::test]
fn todo_window_does_not_publish_an_in_flight_scan_in_power_save(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    fs::write(work.root.join("a.ts"), "// TODO first scan").unwrap();
    work.update(|view, window, cx| {
        view.show_tool_window(ToolWindowId::Todo, window, cx);
        view.sync_todo_window(cx);
        assert!(view.todo_window.task.is_some());
        // Switch policy before returning control to the executor.
        view.set_power_save(true, cx);
    });
    assert_eq!(indexed(&work), Vec::<(String, String)>::new());
    assert!(work.visual.debug_bounds("todo-list").is_none());

    work.update(|view, _, cx| view.set_power_save(false, cx));
    assert_eq!(indexed(&work), [("a.ts".into(), "TODO first scan".into())]);
    work.read(|view, _| assert!(view.todo_window.settled()));
}

#[gpui::test]
fn todo_window_empty_body_reports_power_save_before_the_first_scan(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    fs::write(work.root.join("a.ts"), "// TODO waiting to be indexed").unwrap();
    work.update(|view, _, cx| view.set_power_save(true, cx));
    show(&mut work);
    assert!(work.visual.debug_bounds("todo-empty").is_some());
    work.read(|view, _| {
        assert!(!view.todo_window.started);
        assert_eq!(view.todo_empty_message(), "Paused in Power Save Mode");
    });
}

#[gpui::test]
fn todo_window_pauses_initial_scan_and_pending_updates_in_power_save(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    let path = work.root.join("a.ts");
    fs::write(&path, "// TODO first\n").unwrap();
    work.open(&path);
    work.update(|view, _, cx| view.set_power_save(true, cx));
    show(&mut work);
    assert!(work.visual.debug_bounds("todo-power-save").is_some());
    work.read(|view, _| assert!(!view.todo_window.started));
    work.update(|view, _, cx| view.set_power_save(false, cx));
    assert_eq!(indexed(&work), [("a.ts".into(), "TODO first".into())]);

    work.update(|view, window, cx| {
        view.set_power_save(true, cx);
        view.focus_editor(window, cx);
    });
    work.keys("cmd-up cmd-right space n e w cmd-s");
    fs::write(work.root.join("b.ts"), "// FIXME second").unwrap();
    watch(&mut work, change("b.ts", ChangeKind::Changed));
    finish_debounce(&mut work);
    assert_eq!(indexed(&work), [("a.ts".into(), "TODO first".into())]);
    work.read(|view, _| assert_eq!(view.todo_window.pending.files.len(), 2));
    work.update(|view, _, cx| view.set_power_save(false, cx));
    assert_eq!(
        indexed(&work),
        [
            ("a.ts".into(), "TODO first new".into()),
            ("b.ts".into(), "FIXME second".into()),
        ]
    );
    work.read(|view, _| assert!(view.todo_window.settled()));
}

#[gpui::test]
fn todo_window_changed_files_uses_the_repo_with_commit_hidden(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let mut work = Workbench::new(cx);
    let fixture = Fixture::new();
    fs::create_dir(fixture.root.join("project")).unwrap();
    fixture.commit_file("project/a.ts", "// TODO tracked\n");
    fixture.commit_file("project/b.ts", "// TODO unchanged\n");
    fs::write(fixture.root.join("project/a.ts"), "// TODO changed\n").unwrap();
    let git_dir = tempest_git::discover(&fixture.root).unwrap().git_dir;
    let session = GitSession::start(fixture.open(), &git_dir, &fixture.support, false).unwrap();
    work.update(|view, _, cx| {
        view.open_project(fixture.root.join("project"), cx);
        view.install_git_session(session, cx);
    });
    work.read(|view, _| view.git.session.as_ref().unwrap().drain());
    work.update(|_, _, _| {});
    show(&mut work);
    let tab = work
        .visual
        .debug_bounds("todo-changed-files")
        .unwrap()
        .center();
    click(&mut work.visual, tab);
    work.update(|_, _, _| {});
    work.read(|view, _| {
        assert!(!view.dock.showing(ToolWindowId::Commit));
        assert_eq!(
            view.todo_window.scope,
            ScopeRef::BuiltIn(BuiltIn::ChangedFiles)
        );
        let tree = &view.todo_window.model.tree;
        assert_eq!(tree.len(), 2);
        assert!(matches!(tree.get(&tree.rows()[1].key), Some(Row::Hit(item))
            if item.path == Path::new("a.ts")));
    });
}

fn visible_files(work: &Workbench) -> Vec<String> {
    work.read(|view, _| {
        let tree = &view.todo_window.model.tree;
        tree.rows()
            .iter()
            .filter_map(|row| match tree.get(&row.key) {
                Some(Row::File { path, .. }) => Some(path.to_str().unwrap().to_owned()),
                _ => None,
            })
            .collect()
    })
}

fn named_todo_scope(cx: &mut TestAppContext) -> Workbench {
    let mut work = Workbench::new(cx);
    fs::write(work.root.join("a.ts"), "// TODO source").unwrap();
    fs::write(work.root.join("a.test.ts"), "// TODO test").unwrap();
    fs::create_dir_all(work.root.join(CONFIG_PATH).parent().unwrap()).unwrap();
    fs::write(
        work.root.join(CONFIG_PATH),
        r#"{"scopes":[{"name":"Source","pattern":"*.ts && !*.test.ts"}]}"#,
    )
    .unwrap();
    watch(&mut work, change(CONFIG_PATH, ChangeKind::Changed));
    show(&mut work);
    work
}

#[gpui::test]
fn todo_window_filters_by_a_user_scope(cx: &mut TestAppContext) {
    let mut work = named_todo_scope(cx);
    assert_eq!(visible_files(&work), ["a.test.ts", "a.ts"]);
    work.update(|view, _, cx| view.set_todo_scope(ScopeRef::User("Source".into()), cx));
    assert_eq!(visible_files(&work), ["a.ts"]);

    fs::write(
        work.root.join(CONFIG_PATH),
        r#"{"scopes":[{"name":"Source","pattern":"*.test.ts"}]}"#,
    )
    .unwrap();
    watch(&mut work, change(CONFIG_PATH, ChangeKind::Changed));
    work.update(|_, _, _| {});
    assert_eq!(visible_files(&work), ["a.test.ts"]);
}

#[gpui::test]
fn todo_window_follows_a_renamed_scope(cx: &mut TestAppContext) {
    let mut work = named_todo_scope(cx);
    work.update(|view, _, cx| view.set_todo_scope(ScopeRef::User("Source".into()), cx));
    let loaded = ScopeFile::load(&work.root).unwrap();
    let mut scope: Scope = loaded.scopes()[0].scope.clone();
    scope.name = "Renamed".into();
    save_scopes(&work.root, &loaded, &[(Some(0), scope)]).unwrap();
    let file = ScopeFile::load(&work.root);
    work.update(|view, _, cx| {
        view.install_scopes(file, &[("Source".into(), "Renamed".into())], cx);
    });
    work.read(|view, _| assert_eq!(view.todo_window.scope, ScopeRef::User("Renamed".into())));
    assert_eq!(visible_files(&work), ["a.ts"]);
}

#[gpui::test]
fn todo_window_falls_back_to_project_when_its_scope_is_deleted(cx: &mut TestAppContext) {
    let mut work = named_todo_scope(cx);
    work.update(|view, _, cx| view.set_todo_scope(ScopeRef::User("Source".into()), cx));
    assert_eq!(visible_files(&work), ["a.ts"]);
    fs::remove_file(work.root.join(CONFIG_PATH)).unwrap();
    watch(&mut work, change(CONFIG_PATH, ChangeKind::Removed));
    work.update(|_, _, _| {});
    work.read(|view, _| {
        assert_eq!(
            view.todo_window.scope,
            ScopeRef::BuiltIn(BuiltIn::ProjectFiles)
        )
    });
    assert_eq!(visible_files(&work), ["a.test.ts", "a.ts"]);
}

#[gpui::test]
fn todo_window_open_files_tracks_new_tabs(cx: &mut TestAppContext) {
    let mut work = named_todo_scope(cx);
    work.update(|view, _, cx| view.set_todo_scope(ScopeRef::BuiltIn(BuiltIn::OpenFiles), cx));
    assert!(visible_files(&work).is_empty());
    work.open(&work.root.join("a.ts"));
    assert_eq!(visible_files(&work), ["a.ts"]);
    work.open(&work.root.join("a.test.ts"));
    assert_eq!(visible_files(&work), ["a.test.ts", "a.ts"]);
}

#[gpui::test]
fn todo_window_project_switch_drops_old_index_and_pending_work(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    fs::write(work.root.join("a.ts"), "// TODO old project").unwrap();
    show(&mut work);
    assert_eq!(indexed(&work).len(), 1);

    watch(&mut work, ProjectEvent::Rescan);
    let replacement = tempfile::tempdir().unwrap();
    fs::write(replacement.path().join("b.ts"), "// TODO new project").unwrap();
    let old_file = work.root.join("a.ts").canonicalize().unwrap();
    work.update(|view, _, cx| {
        assert!(view.todo_window.pending.rescan);
        view.todo_document_saved(
            &old_file,
            &tempest_text::Buffer::new("// TODO old project"),
            cx,
        );
        assert!(view.todo_window.task.is_some());
        view.open_project(replacement.path().to_owned(), cx);
        assert!(!view.todo_window.started);
        assert!(view.todo_window.task.is_none());
        assert!(view.todo_window.pending.is_empty());
        assert!(view.todo_window.snapshot.is_empty());
    });
    finish_debounce(&mut work);
    if !work.read(|view, _| view.dock.showing(ToolWindowId::Todo)) {
        show(&mut work);
    }
    assert_eq!(indexed(&work), [("b.ts".into(), "TODO new project".into())]);
}

#[gpui::test]
fn todo_window_shows_scan_errors_and_recovers_on_rescan(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    fs::remove_dir_all(&work.root).unwrap();
    show(&mut work);
    assert!(work.visual.debug_bounds("todo-scan-error").is_some());
    work.read(|view, _| assert!(view.todo_window.error.is_some()));

    fs::create_dir(&work.root).unwrap();
    fs::write(work.root.join("a.ts"), "// TODO recovered").unwrap();
    watch(&mut work, ProjectEvent::Rescan);
    finish_debounce(&mut work);
    assert_eq!(indexed(&work), [("a.ts".into(), "TODO recovered".into())]);
    assert!(work.visual.debug_bounds("todo-scan-error").is_none());
}

mod virtualized_list {
    use super::*;

    #[gpui::test]
    fn todo_window_paints_only_the_visible_rows_of_thousands_of_hits(cx: &mut TestAppContext) {
        let mut work = Workbench::new(cx);
        let stress = work.root.join("stress");
        fs::create_dir(&stress).unwrap();
        let source: String = (1..=10).map(|n| format!("// TODO item {n}\n")).collect();
        for index in 0..300 {
            fs::write(stress.join(format!("file-{index:03}.ts")), &source).unwrap();
        }
        show(&mut work);
        assert_eq!(indexed(&work).len(), 3_000);
        let rows = work.read(|view, _| view.todo_window.model.tree.len());
        assert_eq!(rows, 3_300);
        assert!(work.visual.debug_bounds("todo-list").is_some());
        assert!(work.visual.debug_bounds("todo-row-0").is_some());
        assert!(work.visual.debug_bounds("todo-row-1").is_some());
        for far in ["todo-row-200", "todo-row-1650", "todo-row-3299"] {
            assert!(
                work.visual.debug_bounds(far).is_none(),
                "{far} was built although it is far below the viewport"
            );
        }
    }
}

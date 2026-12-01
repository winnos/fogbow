use crate::{
    actions,
    foundation::Foundation,
    project_switch,
    state::{
        actions::ActionId,
        analysis::Level,
        analysis_store::{Stored, Writer},
        settings::Settings,
        theme::Appearance,
    },
    theme_adapter::ThemeAdapter,
};
use gpui::{Entity, TestAppContext, VisualTestContext};
use gpui_component::Root;
use std::{fs, path::Path, time::Duration};

fn init(cx: &mut TestAppContext) {
    cx.update(|app| {
        gpui_component::init(app);
        app.set_global(ThemeAdapter::new(Appearance::Dark));
        app.bind_keys(actions::key_bindings(app));
    });
}

fn shell(
    root: &Path,
    support: &Path,
    cx: &mut TestAppContext,
) -> (Entity<Foundation>, VisualTestContext) {
    let window = cx.add_window(|window, cx| {
        let mut view = Foundation::new(window, cx);
        view.config_directory = Some(support.to_owned());
        view.open_project(root.to_owned(), cx);
        view.show_shell(cx);
        window.activate_window();
        view
    });
    let visual = VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    (window.root(cx).unwrap(), visual)
}

fn open(view: &Entity<Foundation>, path: &Path, visual: &mut VisualTestContext) {
    view.update(visual, |view, cx| view.open_document(path.to_owned(), cx));
    visual.run_until_parked();
}

fn saved(support: &Path, root: &Path) -> Option<Stored> {
    Writer::load(support, &root.canonicalize().unwrap()).1
}

#[gpui::test]
fn power_save_persists_across_a_project_reopen(cx: &mut TestAppContext) {
    init(cx);
    let project = tempfile::tempdir().unwrap();
    let support = tempfile::tempdir().unwrap();
    let (view, mut visual) = shell(project.path(), support.path(), cx);
    let file = project.path().join("main.ts");
    fs::write(&file, "const n = 1;").unwrap();
    open(&view, &file, &mut visual);

    visual.dispatch_action(actions::TogglePowerSave);
    visual.run_until_parked();
    view.read_with(&visual, |view, _| {
        assert!(view.power_save());
        assert_eq!(view.highlighting_level(), Some(Level::All));
        assert_eq!(
            view.documents.active().unwrap().analysis.effective,
            Level::Syntax
        );
    });
    assert!(saved(support.path(), project.path()).is_none());
    visual.executor().advance_clock(Duration::from_millis(250));
    visual.run_until_parked();
    assert!(saved(support.path(), project.path()).unwrap().power_save);

    let mut restart = cx.new_app();
    init(&mut restart);
    let (restored, visual) = shell(project.path(), support.path(), &mut restart);
    assert!(restored.read_with(&visual, |view, _| view.power_save()));
}

#[gpui::test]
fn a_file_level_persists_per_project_and_follows_a_rename(cx: &mut TestAppContext) {
    init(cx);
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let project = root.join("project");
    let alias = root.join("alias");
    let support = root.join("support");
    fs::create_dir_all(project.join("src")).unwrap();
    fs::create_dir(project.join("target")).unwrap();
    std::os::unix::fs::symlink(&project, &alias).unwrap();
    fs::write(project.join("src/old.ts"), "const n = 1;").unwrap();
    let (view, mut visual) = shell(&alias, &support, cx);
    open(&view, &alias.join("src/old.ts"), &mut visual);
    visual.dispatch_action(actions::HighlightSyntaxOnly);
    visual.run_until_parked();
    assert_eq!(
        view.read_with(&visual, |view, _| view.highlighting_level()),
        Some(Level::Syntax)
    );
    view.update(&mut visual, |view, cx| {
        view.request_tree_rename(
            alias.join("src/old.ts"),
            alias.join("src/new.ts"),
            false,
            false,
            cx,
        )
    });
    visual.run_until_parked();
    assert!(project.join("src/new.ts").is_file());
    assert_eq!(
        view.read_with(&visual, |view, _| view.highlighting_level()),
        Some(Level::Syntax)
    );
    view.update(&mut visual, |view, cx| {
        view.request_tree_rename(alias.join("src"), alias.join("target/src"), true, false, cx)
    });
    visual.run_until_parked();
    assert!(project.join("target/src/new.ts").is_file());
    assert_eq!(
        view.read_with(&visual, |view, _| view.highlighting_level()),
        Some(Level::Syntax)
    );
    visual.executor().advance_clock(Duration::from_millis(250));
    visual.run_until_parked();
    assert_eq!(
        saved(&support, &project).unwrap().levels,
        [("target/src/new.ts".into(), Level::Syntax)]
    );

    let mut restart = cx.new_app();
    init(&mut restart);
    let (restored, mut visual) = shell(&project, &support, &mut restart);
    open(&restored, &project.join("target/src/new.ts"), &mut visual);
    assert_eq!(
        restored.read_with(&visual, |view, _| view.highlighting_level()),
        Some(Level::Syntax)
    );
}

#[gpui::test]
fn levels_of_one_project_do_not_leak_into_another(cx: &mut TestAppContext) {
    init(cx);
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let support = tempfile::tempdir().unwrap();
    for project in [&first, &second] {
        fs::write(project.path().join("main.ts"), "const n = 1;").unwrap();
    }
    let (view, mut visual) = shell(first.path(), support.path(), cx);
    open(&view, &first.path().join("main.ts"), &mut visual);
    visual.dispatch_action(actions::HighlightNone);
    visual.dispatch_action(actions::TogglePowerSave);
    visual.run_until_parked();
    assert_eq!(
        view.read_with(&visual, |view, _| view.highlighting_level()),
        Some(Level::None)
    );
    visual.executor().advance_clock(Duration::from_millis(250));
    visual.run_until_parked();

    let (other, mut visual) = shell(second.path(), support.path(), cx);
    open(&other, &second.path().join("main.ts"), &mut visual);
    other.read_with(&visual, |view, app| {
        assert_eq!(view.highlighting_level(), Some(Level::All));
        assert!(!view.power_save());
        assert!(crate::analysis::checked_actions(app).is_empty());
    });
}

#[gpui::test]
fn the_level_actions_are_disabled_for_an_uncovered_file(cx: &mut TestAppContext) {
    init(cx);
    let project = tempfile::tempdir().unwrap();
    let support = tempfile::tempdir().unwrap();
    let (view, mut visual) = shell(project.path(), support.path(), cx);
    for (name, covered) in [("main.txt", false), ("main.ts", true)] {
        let file = project.path().join(name);
        fs::write(&file, "const n = 1;").unwrap();
        open(&view, &file, &mut visual);
        let context = view.read_with(&visual, |view, _| view.action_context());
        for action in [
            ActionId::HighlightAllProblems,
            ActionId::HighlightSyntaxOnly,
            ActionId::HighlightNone,
        ] {
            assert_eq!(action.spec().enabled(&context, true), covered);
            visual.update(|window, app| {
                assert_eq!(
                    window.is_action_available(actions::action(action).as_ref(), app),
                    covered
                )
            });
        }
    }
}

#[gpui::test]
fn quit_and_project_switch_flush_the_pending_write(cx: &mut TestAppContext) {
    init(cx);
    cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let support = root.path().join("support");
    let first = root.path().canonicalize().unwrap().join("first");
    let second = root.path().canonicalize().unwrap().join("second");
    for project in [&first, &second] {
        fs::create_dir(project).unwrap();
        tempest_project::TrustStore::load(&support)
            .trust(project)
            .unwrap();
    }
    cx.update(|app| project_switch::install(support.clone(), &first, |_| {}, app));
    let window = cx.add_window(|window, cx| {
        let view = project_switch::build_root(
            window,
            cx,
            first.clone(),
            None,
            support.clone(),
            Ok(Settings::default()),
        );
        window.activate_window();
        Root::new(view, window, cx)
    });
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    visual.dispatch_action(actions::TogglePowerSave);
    assert!(saved(&support, &first).is_none());
    visual.dispatch_action(project_switch::OpenRecentProject {
        path: second.clone(),
    });
    visual.run_until_parked();
    let active = window
        .root(&mut visual)
        .unwrap()
        .read_with(&visual, |root, _| {
            root.view().clone().downcast::<Foundation>().unwrap()
        });
    active.read_with(&visual, |view, _| {
        assert_eq!(view.project_root.as_deref(), Some(second.as_path()));
        assert!(!view.power_save());
    });
    assert!(
        saved(&support, &first)
            .expect("project switch must flush")
            .power_save
    );

    visual.dispatch_action(actions::TogglePowerSave);
    assert!(saved(&support, &second).is_none());
    cx.quit();
    assert!(
        saved(&support, &second)
            .expect("quit must flush")
            .power_save
    );
}

#[gpui::test]
fn a_level_set_while_pruning_runs_is_kept(cx: &mut TestAppContext) {
    init(cx);
    let project = tempfile::tempdir().unwrap();
    let root = project.path().canonicalize().unwrap();
    let support = tempfile::tempdir().unwrap();
    let file = root.join("editing.ts");
    fs::write(&file, "const n = 1;").unwrap();
    let (view, mut visual) = shell(&root, support.path(), cx);
    open(&view, &file, &mut visual);
    Writer::load(support.path(), &root)
        .0
        .write(
            1,
            &Stored {
                power_save: false,
                levels: vec![
                    ("editing.ts".into(), Level::Syntax),
                    ("gone.ts".into(), Level::Syntax),
                ],
            },
        )
        .unwrap();
    fs::remove_file(&file).unwrap();
    view.update(&mut visual, |view, cx| {
        view.load_analysis(cx);
        assert_eq!(view.highlighting_level(), Some(Level::Syntax));
        view.set_highlighting_level(Level::None, cx);
    });
    visual.run_until_parked();
    visual.executor().advance_clock(Duration::from_millis(250));
    visual.run_until_parked();
    assert_eq!(
        saved(support.path(), &root).unwrap().levels,
        [("editing.ts".into(), Level::None)]
    );
}

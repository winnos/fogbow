use std::fs;

use gpui::{
    AnyWindowHandle, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, TestAppContext,
    VisualTestContext,
};
use tempest_process::ExitStatus;

use crate::{
    actions,
    foundation::Foundation,
    run_tests::{Fixture, wait},
    state::{dock::ToolWindowId, npm_scripts::Row, runs::State, scenes::Step, theme::Appearance},
    theme_adapter::{ThemeAdapter, register_fonts},
};

fn redraw(window: AnyWindowHandle, cx: &mut TestAppContext) {
    window
        .update(cx, |_, window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        })
        .unwrap();
    cx.run_until_parked();
}

fn click(f: &Fixture, selector: &'static str, count: usize, cx: &mut TestAppContext) {
    let window = f.window.into();
    redraw(window, cx);
    let mut visual = VisualTestContext::from_window(window, cx);
    let position = visual.debug_bounds(selector).expect(selector).center();
    visual.simulate_event(MouseDownEvent {
        button: MouseButton::Left,
        position,
        modifiers: Modifiers::default(),
        click_count: count,
        first_mouse: false,
    });
    visual.simulate_event(MouseUpEvent {
        button: MouseButton::Left,
        position,
        modifiers: Modifiers::default(),
        click_count: count,
    });
    cx.run_until_parked();
}

fn open(f: &Fixture, cx: &mut TestAppContext) {
    redraw(f.window.into(), cx);
    cx.dispatch_action(f.window.into(), actions::NpmScripts);
    redraw(f.window.into(), cx);
    assert!(visible(f, "dock-right", cx));
    f.view(cx).read_with(cx, |view, _| {
        assert!(view.dock.showing(ToolWindowId::NpmScripts));
        assert!(view.dock_focused());
    });
}

fn wait_for_rows(f: &Fixture, count: usize, cx: &mut TestAppContext) {
    wait(cx, |cx| {
        f.view(cx)
            .read_with(cx, |view, _| view.npm_scripts.model.rows.len() == count)
    });
}

fn wait_for_exit(f: &Fixture, label: &str, cx: &mut TestAppContext) {
    wait(cx, |cx| {
        f.view(cx).read_with(cx, |view, _| {
            view.dock.showing(ToolWindowId::Run)
                && view.runs.model.current().is_some_and(|run| {
                    run.label == label && run.state == State::Exited(ExitStatus::Code(0))
                })
        })
    });
}

fn visible(f: &Fixture, selector: &'static str, cx: &mut TestAppContext) -> bool {
    redraw(f.window.into(), cx);
    VisualTestContext::from_window(f.window.into(), cx)
        .debug_bounds(selector)
        .is_some()
}

#[gpui::test]
fn scripts_are_listed_without_spawning_anything(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.manager("printf spawned > spawn.marker");
    fs::create_dir(f.project.join("site")).unwrap();
    fs::write(
        f.project.join("package.json"),
        r#"{"name":"root","workspaces":["site"],"scripts":{"build":"exit 0"}}"#,
    )
    .unwrap();
    fs::write(
        f.project.join("site/package.json"),
        r#"{"name":"site","scripts":{"dev":"exit 0"}}"#,
    )
    .unwrap();
    assert!(!visible(&f, "npm-scripts-list", cx));
    open(&f, cx);
    wait_for_rows(&f, 4, cx);
    assert!(visible(&f, "npm-scripts-list", cx));
    f.view(cx).read_with(cx, |view, _| {
        assert!(view.dock.showing(ToolWindowId::NpmScripts));
        assert!(view.runs.model.entries().is_empty());
    });
    for dir in [&f.project, &f.project.join("site")] {
        assert!(!dir.join("spawn.marker").exists());
    }
}

#[gpui::test]
fn enter_runs_the_selected_script_into_the_run_tab(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.manager(r#"[ "$2" = test ]"#);
    open(&f, cx);
    wait_for_rows(&f, 3, cx);
    cx.simulate_keystrokes(f.window.into(), "down enter");
    wait_for_exit(&f, "test", cx);
    assert_eq!(f.leaders("test").len(), 1);
    assert!(f.leaders("build").is_empty());
}

#[gpui::test]
fn double_click_runs_a_script_into_the_run_tab(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.manager(r#"[ "$2" = build ]"#);
    open(&f, cx);
    wait_for_rows(&f, 3, cx);
    click(&f, "npm-row-1", 2, cx);
    wait_for_exit(&f, "build", cx);
    assert_eq!(f.leaders("build").len(), 1);
    assert!(visible(&f, "dock", cx));
    assert!(visible(&f, "dock-right", cx));
    assert!(visible(&f, "npm-scripts-list", cx));
}

#[gpui::test]
fn running_a_script_from_the_list_and_closing_its_tab_leaves_no_child(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.manager(
        r#"
        trap 'wait "$child"; exit 143' TERM
        /bin/sleep 60 &
        child=$!
        printf '%s\n' "$child" > "$2.child"
        wait "$child"
    "#,
    );
    open(&f, cx);
    wait_for_rows(&f, 3, cx);
    click(&f, "npm-run-1", 1, cx);
    let job = f.wait_for_job("build", 0, cx);
    click(&f, "run-close-0", 1, cx);
    wait(cx, |_| job.stopped());
    job.assert_stopped();
}

#[gpui::test]
fn an_untrusted_project_lists_scripts_and_disables_run(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, false);
    f.manager("printf spawned > spawn.marker");
    f.view(cx)
        .update(cx, |view, cx| view.answer_folder_trust(false, cx));
    open(&f, cx);
    wait_for_rows(&f, 3, cx);
    assert!(visible(&f, "npm-scripts-untrusted", cx));
    f.view(cx)
        .read_with(cx, |view, _| assert!(!view.npm_can_run()));
    cx.simulate_keystrokes(f.window.into(), "enter");
    click(&f, "npm-run-1", 1, cx);
    click(&f, "npm-row-1", 2, cx);
    f.view(cx)
        .read_with(cx, |view, _| assert!(view.runs.model.entries().is_empty()));
    assert!(!f.project.join("spawn.marker").exists());
}

#[gpui::test]
fn refresh_picks_up_a_new_script(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    open(&f, cx);
    wait_for_rows(&f, 3, cx);
    fs::write(
        f.project.join("package.json"),
        r#"{"scripts":{"build":"exit 0","test":"exit 0","dev":"exit 0"}}"#,
    )
    .unwrap();
    click(&f, "npm-refresh", 1, cx);
    wait_for_rows(&f, 4, cx);
    f.view(cx).read_with(cx, |view, _| {
        assert!(
            matches!(&view.npm_scripts.model.rows[3], Row::Script { label, .. } if label == "dev")
        );
    });
}

#[gpui::test]
fn a_project_without_a_manifest_shows_the_empty_state(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    fs::remove_file(f.project.join("package.json")).unwrap();
    open(&f, cx);
    wait(cx, |cx| visible(&f, "dock-empty", cx));
    assert!(!visible(&f, "npm-scripts-error", cx));
    assert_eq!(
        f.view(cx)
            .read_with(cx, |view, _| view.npm_scripts.model.selected),
        None
    );
}

#[gpui::test]
fn an_invalid_manifest_shows_the_discovery_error(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    fs::write(f.project.join("package.json"), "{").unwrap();
    open(&f, cx);
    wait(cx, |cx| visible(&f, "npm-scripts-error", cx));
    assert!(!visible(&f, "dock-empty", cx));
}

#[gpui::test]
fn a_script_name_with_a_newline_renders_on_one_line(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    fs::write(
        f.project.join("package.json"),
        r#"{"name":"pkg\u202e\rname","scripts":{"two\nlines":"exit 0"}}"#,
    )
    .unwrap();
    open(&f, cx);
    wait_for_rows(&f, 2, cx);
    f.view(cx).read_with(cx, |view, _| {
        assert!(matches!(
            view.npm_scripts.model.rows.as_slice(),
            [Row::Package { name, .. }, Row::Script { label, .. }]
                if name == "pkg��name" && label == "two�lines"
        ));
        let identity = view.npm_scripts.model.identity_for(1).unwrap();
        assert_matches_raw_script(identity);
    });
    assert!(visible(&f, "npm-row-1", cx));
}

fn assert_matches_raw_script(identity: crate::state::runs::Identity) {
    assert!(
        matches!(identity, crate::state::runs::Identity::Script { script, .. } if script == "two\nlines")
    );
}

#[gpui::test]
fn npm_scenes_arrange_and_draw_in_both_themes(cx: &mut TestAppContext) {
    cx.update(|app| {
        gpui_component::init(app);
        register_fonts(app);
    });
    for appearance in [Appearance::Dark, Appearance::Light] {
        cx.update(|app| app.set_global(ThemeAdapter::new(appearance)));
        for step in [Step::NpmScripts, Step::NpmScriptsUntrusted] {
            let window = cx.add_window(|window, cx| Foundation::new(window, cx));
            for _ in 0..3 {
                window
                    .update(cx, |view, window, cx| {
                        assert!(view.arrange_run_scene(step, window, cx));
                        assert_eq!(view.npm_scripts.model.rows.len(), 7);
                        assert_eq!(view.npm_scripts.model.selected, Some(1));
                        assert_eq!(view.npm_can_run(), step == Step::NpmScripts);
                        assert!(view.runs.model.entries().is_empty());
                    })
                    .unwrap();
            }
            redraw(window.into(), cx);
            let mut visual = VisualTestContext::from_window(window.into(), cx);
            assert!(visual.debug_bounds("npm-scripts-list").is_some());
            assert_eq!(
                visual.debug_bounds("npm-scripts-untrusted").is_some(),
                step == Step::NpmScriptsUntrusted,
            );
        }
    }
}

#[gpui::test]
fn package_headers_show_the_detected_manager(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    fs::write(f.project.join("package.json"), r#"{"name":"root","packageManager":"pnpm@10.0.0","workspaces":["site","app"],"scripts":{"build":"exit 0"}}"#).unwrap();
    for (name, declaration) in [
        (
            "site",
            r#"{"name":"site","packageManager":"yarn@4.1.0","scripts":{"build":"exit 0"}}"#,
        ),
        ("app", r#"{"name":"app","scripts":{"build":"exit 0"}}"#),
    ] {
        let member = f.project.join(name);
        fs::create_dir(&member).unwrap();
        fs::write(member.join("package.json"), declaration).unwrap();
    }
    fs::write(f.project.join("app/package-lock.json"), "{}").unwrap();
    open(&f, cx);
    wait_for_rows(&f, 6, cx);
    f.view(cx).read_with(cx, |view, _| {
        let labels = view
            .npm_scripts
            .model
            .rows
            .iter()
            .filter_map(|row| match row {
                Row::Package { name, manager, .. } => Some((name.as_str(), *manager)),
                _ => None,
            });
        assert!(labels.eq([("root", "pnpm"), ("site", "Yarn Berry"), ("app", "npm")]));
    });
    for selector in ["npm-manager-0", "npm-manager-2", "npm-manager-4"] {
        assert!(visible(&f, selector, cx));
    }
}

#[gpui::test]
fn package_paths_stay_project_relative_under_a_symlinked_root(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    let alias = f.project.with_file_name("alias");
    let member = f.project.join("packages/app");
    fs::create_dir_all(&member).unwrap();
    fs::write(
        f.project.join("package.json"),
        r#"{"workspaces":["packages/*"]}"#,
    )
    .unwrap();
    fs::write(
        member.join("package.json"),
        r#"{"scripts":{"build":"exit 0"}}"#,
    )
    .unwrap();
    std::os::unix::fs::symlink(&f.project, &alias).unwrap();
    f.view(cx)
        .update(cx, |view, cx| view.open_project(alias, cx));
    open(&f, cx);
    wait_for_rows(&f, 2, cx);
    f.view(cx).read_with(cx, |view, _| {
        assert!(matches!(&view.npm_scripts.model.rows[0], Row::Package { relative, .. } if relative == "packages/app"));
    });
    assert!(visible(&f, "npm-manager-0", cx));
}

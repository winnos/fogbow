use std::{fs, os::unix::fs::symlink};

use gpui::{
    Bounds, ClipboardItem, Entity, EntityInputHandler, MouseButton, MouseDownEvent, MouseUpEvent,
    TestAppContext, VisualTestContext, point, size,
};
use tempest_test::{NodeKind, Scope, Status, TestEvent, TestNode, TestReport};

use crate::{
    foundation::Foundation,
    run_tests::Fixture,
    state::{dock::ToolWindowId, scenes::TestScene, test_runs::LastRun, theme::Appearance},
    test_scenes::{RESULTS_FILE, RESULTS_SOURCE},
    theme_adapter::{ThemeAdapter, color, length},
};

fn arrange(
    fixture: &Fixture,
    kind: TestScene,
    cx: &mut TestAppContext,
) -> (Entity<Foundation>, VisualTestContext) {
    fs::write(fixture.project.join(RESULTS_FILE), RESULTS_SOURCE).unwrap();
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            view.arrange_test_scene(kind, &fixture.project, window, cx);
        });
    });
    visual.run_until_parked();
    (owner, visual)
}

fn click(visual: &mut VisualTestContext, selector: &'static str) {
    let position = visual.debug_bounds(selector).expect(selector).center();
    visual.simulate_click(position, Default::default());
    visual.run_until_parked();
}

fn runner_fixture(cx: &mut TestAppContext) -> (Fixture, Entity<Foundation>) {
    let fixture = Fixture::new(cx, true);
    let file = fixture.project.join(RESULTS_FILE);
    fs::write(&file, RESULTS_SOURCE).unwrap();
    install_runner(&fixture);
    let owner = fixture.view(cx);
    owner.update(cx, |view, cx| view.open_document(file, cx));
    cx.run_until_parked();
    (fixture, owner)
}

fn install_runner(fixture: &Fixture) {
    fs::write(
        fixture.project.join("package.json"),
        r#"{"devDependencies":{"jest":"30"}}"#,
    )
    .unwrap();
    let shims = fixture.project.join("node_modules/.bin");
    fs::create_dir_all(&shims).unwrap();
    symlink("/usr/bin/true", shims.join("jest")).unwrap();
}

#[gpui::test]
fn the_tests_window_opens_when_a_run_starts(cx: &mut TestAppContext) {
    let (fixture, owner) = runner_fixture(cx);
    owner.update(cx, |view, cx| {
        assert!(!view.dock.visible_on(crate::state::dock::Side::Bottom));
        view.run_tests(Scope::File(fixture.project.join(RESULTS_FILE)), cx)
            .unwrap();
    });
    cx.run_until_parked();
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    assert!(visual.debug_bounds("dock-tab-tests").is_some());
    assert!(visual.debug_bounds("tests-tree").is_some());
    owner.read_with(&visual, |view, _| {
        assert!(view.dock.showing(ToolWindowId::Tests));
        assert!(view.tests.state.running);
    });
}

#[gpui::test]
fn status_icons_follow_started_and_finished_events(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, true);
    let (owner, mut visual) = arrange(&fixture, TestScene::WindowEmpty, cx);
    let file = fixture.project.join(RESULTS_FILE);
    let epoch = owner.update(&mut visual, |view, cx| {
        let epoch = view.tests.state.begin(LastRun {
            package_dir: fixture.project.clone(),
            scope: Scope::File(file.clone()),
            options: Default::default(),
            coverage: false,
        });
        view.update_test_run(
            epoch,
            Ok(TestEvent::Started {
                file: file.clone(),
                names: vec!["example".into()],
            }),
            cx,
        );
        epoch
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("tests-status-running-2").is_some());
    owner.update(&mut visual, |view, cx| {
        view.update_test_run(
            epoch,
            Ok(TestEvent::Finished {
                file,
                test: TestReport {
                    projects: Vec::new(),
                    names: vec!["example".into()],
                    status: Status::Passed,
                    line: None,
                    duration_ms: Some(3),
                    failures: Vec::new(),
                },
            }),
            cx,
        );
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("tests-status-passed-2").is_some());
}

#[gpui::test]
fn durations_are_right_aligned(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, true);
    let (_, mut visual) = arrange(&fixture, TestScene::WindowResults, cx);
    let short = visual.debug_bounds("tests-duration-3").unwrap();
    let long = visual.debug_bounds("tests-duration-4").unwrap();
    assert_ne!(short.size.width, long.size.width);
    assert_eq!(short.right(), long.right());
}

fn assert_source(owner: &Entity<Foundation>, visual: &VisualTestContext, line: usize) {
    owner.read_with(visual, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.name(), RESULTS_FILE);
        let buffer = doc.buffer.as_ref().unwrap();
        assert_eq!(
            buffer.byte_to_line(doc.selections.selections[0].head),
            line - 1
        );
    });
}

#[gpui::test]
fn enter_or_double_click_opens_the_declaration_line(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, true);
    install_runner(&fixture);
    let (owner, mut visual) = arrange(&fixture, TestScene::WindowResults, cx);
    click(&mut visual, "tests-row-3");
    visual.simulate_keystrokes("enter");
    visual.run_until_parked();
    assert_source(&owner, &visual, 2);

    let position = visual.debug_bounds("tests-row-4").unwrap().center();
    visual.simulate_event(MouseDownEvent {
        button: MouseButton::Left,
        position,
        modifiers: Default::default(),
        click_count: 2,
        first_mouse: false,
    });
    visual.simulate_event(MouseUpEvent {
        button: MouseButton::Left,
        position,
        modifiers: Default::default(),
        click_count: 2,
    });
    visual.run_until_parked();
    assert_source(&owner, &visual, 3);
}

#[gpui::test]
fn a_failure_location_link_opens_its_line(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, true);
    let (owner, mut visual) = arrange(&fixture, TestScene::WindowFailedOutput, cx);
    click(&mut visual, "tests-failure-0-frame-0");
    assert_source(&owner, &visual, 3);
    owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(
            doc.selections.selections[0].head,
            doc.buffer.as_ref().unwrap().line_to_byte(2) + 2
        );
    });
}

#[gpui::test]
fn an_event_batch_rebuilds_rows_once(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, true);
    let (owner, visual) = arrange(&fixture, TestScene::WindowResults, cx);
    let before = owner.update(cx, |view, cx| {
        let before = view.tests.state.rows.rebuilds();
        let file = fixture.project.join(RESULTS_FILE);
        let epoch = view.tests.state.begin(LastRun {
            package_dir: fixture.project.clone(),
            scope: Scope::File(file.clone()),
            options: Default::default(),
            coverage: false,
        });
        for _ in 0..8 {
            view.update_test_run(
                epoch,
                Ok(TestEvent::Started {
                    file: file.clone(),
                    names: vec!["pricing".into(), "totals the order".into()],
                }),
                cx,
            );
        }
        assert_eq!(view.tests.state.rows.rebuilds(), before);
        before
    });
    cx.run_until_parked();
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.tests.state.rows.rebuilds(), before + 1)
    });
}

#[gpui::test]
fn the_tree_renders_only_the_visible_range(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, true);
    let (owner, mut visual) = arrange(&fixture, TestScene::WindowEmpty, cx);
    owner.update(&mut visual, |view, cx| {
        let file = fixture.project.join(RESULTS_FILE);
        let state = &mut view.tests.state;
        state.expect_listing(&file, 0);
        state.set_listed(
            &file,
            0,
            (1..=250)
                .map(|line| TestNode {
                    kind: NodeKind::Test,
                    name: Some(format!("test {line}")),
                    dynamic: false,
                    modifier: None,
                    line,
                    children: Vec::new(),
                })
                .collect(),
        );
        state.begin(LastRun {
            package_dir: fixture.project.clone(),
            scope: Scope::File(file),
            options: Default::default(),
            coverage: false,
        });
        cx.notify();
    });
    visual.run_until_parked();
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.tests.state.rows.len(), 252)
    });
    assert!(visual.debug_bounds("tests-row-2").is_some());
    assert!(visual.debug_bounds("tests-row-251").is_none());
}

#[gpui::test]
fn every_tests_window_scene_arranges_and_paints_in_both_themes(cx: &mut TestAppContext) {
    for theme in [Appearance::Dark, Appearance::Light] {
        for (kind, selectors) in [
            (TestScene::WindowEmpty, &["dock-empty"][..]),
            (
                TestScene::WindowResults,
                &[
                    "tests-status-skipped-5",
                    "tests-status-running-6",
                    "tests-duration-4",
                ][..],
            ),
            (
                TestScene::WindowFailedOutput,
                &[
                    "tests-failure-0",
                    "tests-failure-0-frame-0",
                    "tests-console",
                ][..],
            ),
            (
                TestScene::WindowSearchTelex,
                &["tests-search", "tests-row-3"][..],
            ),
        ] {
            let fixture = Fixture::new(cx, true);
            cx.update(|app| app.set_global(ThemeAdapter::new(theme)));
            let (owner, mut visual) = arrange(&fixture, kind, cx);
            assert!(owner.read_with(&visual, |view, _| view.test_scene_ready(kind)));
            for selector in selectors {
                assert!(
                    visual.debug_bounds(selector).is_some(),
                    "{theme:?} {kind:?} {selector}"
                );
            }
        }
    }
}

fn running_fixture(cx: &mut TestAppContext) -> (Fixture, Entity<Foundation>, Scope) {
    let (fixture, owner) = runner_fixture(cx);
    let scope = Scope::Test {
        file: fixture.project.join(RESULTS_FILE),
        names: vec!["pricing".into(), "totals the order".into()],
    };
    owner.update(cx, |view, cx| view.run_tests(scope.clone(), cx).unwrap());
    cx.run_until_parked();
    (fixture, owner, scope)
}

#[gpui::test]
fn the_finished_failure_scene_enables_reruns_and_disables_stop(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, false);
    let (owner, visual) = arrange(&fixture, TestScene::WindowFailedOutput, cx);
    owner.read_with(&visual, |view, _| {
        let state = view.action_context();
        assert!(
            state.tests_can_rerun,
            "Rerun is disabled after a finished run"
        );
        assert!(
            state.tests_have_failures,
            "Rerun Failed needs the failed test"
        );
        assert!(
            !view.tests.state.running,
            "Stop is enabled after a finished run"
        );
    });
}

#[gpui::test]
fn rerun_repeats_the_last_request(cx: &mut TestAppContext) {
    let (fixture, owner, scope) = running_fixture(cx);
    let another = fixture.project.join("other.js");
    fs::write(&another, "export {};").unwrap();
    owner.update(cx, |view, cx| view.open_document(another, cx));
    cx.run_until_parked();
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    click(&mut visual, "tests-rerun");
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.documents.active().unwrap().name(), "other.js");
        assert_eq!(view.tests.requests.len(), 2);
        assert_eq!(view.tests.requests[0], view.tests.requests[1]);
        assert_eq!(view.tests.requests[1].scope, scope);
    });
}

#[gpui::test]
fn rerun_failed_sends_the_failed_leaves(cx: &mut TestAppContext) {
    let (fixture, owner, _) = running_fixture(cx);
    let file = fixture.project.join(RESULTS_FILE);
    let names = vec!["pricing".into(), "rounds fractional tax".into()];
    owner.update(cx, |view, cx| {
        let epoch = view
            .tests
            .state
            .begin(view.tests.state.last.clone().unwrap());
        view.update_test_run(
            epoch,
            Ok(TestEvent::Finished {
                file: file.clone(),
                test: TestReport {
                    projects: Vec::new(),
                    names: names.clone(),
                    status: Status::Failed,
                    line: None,
                    duration_ms: None,
                    failures: Vec::new(),
                },
            }),
            cx,
        );
        view.stop_tests(cx);
    });
    cx.run_until_parked();
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    click(&mut visual, "tests-rerun-failed");
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.tests.requests.len(), 2);
        assert_eq!(
            view.tests.requests[1].scope,
            Scope::Failed(vec![(file, names)])
        );
        assert!(view.tests.state.running);
    });
}

#[gpui::test]
fn rerun_failed_is_disabled_without_failures(cx: &mut TestAppContext) {
    let (fixture, owner, _) = running_fixture(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    click(&mut visual, "tests-rerun-failed");
    owner.read_with(&visual, |view, _| {
        assert!(!view.action_context().tests_have_failures);
        assert_eq!(view.tests.requests.len(), 1);
    });
}

#[gpui::test]
fn rerun_failed_uses_only_the_last_package_and_runner(cx: &mut TestAppContext) {
    use tempest_test::RunnerKind::{Jest, Vitest};

    let (fixture, owner) = runner_fixture(cx);
    let package = fixture.project.join("nested");
    let file = package.join("current.test.js");
    owner.update(cx, |view, cx| {
        for (kind, directory, path, name) in [
            (
                Jest,
                &fixture.project,
                fixture.project.join(RESULTS_FILE),
                "other package",
            ),
            (Vitest, &package, file.clone(), "other runner"),
        ] {
            view.tests.last_runner = Some(kind);
            let epoch = view.tests.state.begin(LastRun {
                package_dir: directory.clone(),
                scope: Scope::File(path.clone()),
                options: Default::default(),
                coverage: false,
            });
            view.update_test_run(epoch, Ok(failed_test(path, name)), cx);
            view.stop_tests(cx);
        }
        view.tests.last_runner = Some(Jest);
        let epoch = view.tests.state.begin(LastRun {
            package_dir: package,
            scope: Scope::File(file.clone()),
            options: Default::default(),
            coverage: false,
        });
        assert!(!view.action_context().tests_have_failures);
        view.rerun_tests(true, cx);
        assert!(view.tests.requests.is_empty());
        view.update_test_run(epoch, Ok(failed_test(file.clone(), "current")), cx);
        assert!(view.action_context().tests_have_failures);
        view.rerun_tests(true, cx);
        assert_eq!(
            view.tests.requests[0].scope,
            Scope::Failed(vec![(file, vec!["current".into()])]),
        );
    });
}

fn failed_test(file: std::path::PathBuf, name: &str) -> TestEvent {
    TestEvent::Finished {
        file,
        test: TestReport {
            projects: Vec::new(),
            names: vec![name.into()],
            status: Status::Failed,
            line: None,
            duration_ms: None,
            failures: Vec::new(),
        },
    }
}

#[gpui::test]
fn stop_cancels_the_run_and_returns_the_toolbar_to_idle(cx: &mut TestAppContext) {
    let (fixture, owner, _) = running_fixture(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    click(&mut visual, "tests-stop");
    owner.read_with(&visual, |view, _| assert!(!view.tests.state.running));
    click(&mut visual, "tests-rerun");
    owner.read_with(&visual, |view, _| assert!(view.tests.state.running));
}

fn mark_search(owner: &Entity<Foundation>, visual: &mut VisualTestContext) {
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, "tiếng", None, window, cx);
        })
    });
    visual.run_until_parked();
}

#[gpui::test]
fn the_tests_search_field_shows_telex_marked_text_and_filters_live(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, true);
    let (owner, mut visual) = arrange(&fixture, TestScene::WindowResults, cx);
    click(&mut visual, "tests-search");
    mark_search(&owner, &mut visual);
    assert!(visual.debug_bounds("tests-row-3").is_some());
    assert!(visual.debug_bounds("tests-row-4").is_none());
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            let input = view.text_target().unwrap();
            assert_eq!(input.text(), "tiếng");
            assert_eq!(input.buffer.serialize(), "");
            let tree = view.tests.state.visible_rows();
            assert_eq!(
                tree.get(&tree.rows()[3].key).unwrap().name,
                "formats tiếng Việt"
            );
            let mark = view
                .bounds_for_range(0..5, view.input.line_bounds.unwrap(), window, cx)
                .unwrap();
            let adapter = cx.global::<ThemeAdapter>();
            let hairline = length(adapter.scales.border.hairline);
            let underline = Bounds::new(
                point(mark.origin.x, mark.bottom() - hairline),
                size(mark.size.width, hairline),
            );
            let snapped = Bounds::from_corners(
                window.pixel_snap_point(underline.origin),
                window.pixel_snap_point(underline.bottom_right()),
            )
            .scale(window.scale_factor());
            assert!(window.painted_quads().iter().any(|quad| {
                quad.background == color(adapter.theme.color.text_primary).into()
                    && quad.bounds == snapped
            }));
        })
    });
}

#[gpui::test]
fn enter_while_composing_in_the_tests_search_commits_the_mark_and_does_not_open_a_row(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx, true);
    let (owner, mut visual) = arrange(&fixture, TestScene::WindowResults, cx);
    click(&mut visual, "tests-row-7");
    click(&mut visual, "tests-search");
    mark_search(&owner, &mut visual);
    visual.simulate_keystrokes("enter");
    visual.run_until_parked();
    owner.read_with(&visual, |view, _| {
        assert!(view.tests_search_focused());
        assert_eq!(view.tests_panel.search.buffer.serialize(), "tiếng");
        assert!(view.tests_panel.search.composition().is_none());
        assert!(view.tests.state.visible_rows().selected().is_some());
        assert!(view.documents.active().is_none());
    });
}

#[gpui::test]
fn escape_while_composing_in_the_tests_search_cancels_the_mark_and_keeps_the_query(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx, true);
    let (owner, mut visual) = arrange(&fixture, TestScene::WindowResults, cx);
    click(&mut visual, "tests-search");
    visual.simulate_input("totals");
    mark_search(&owner, &mut visual);
    assert!(visual.debug_bounds("tests-no-matches").is_some());
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    owner.read_with(&visual, |view, _| {
        assert!(view.tests_search_focused());
        assert_eq!(view.tests_panel.search.text(), "totals");
        assert!(view.tests_panel.search.composition().is_none());
        let tree = view.tests.state.visible_rows();
        assert_eq!(
            tree.get(&tree.rows()[3].key).unwrap().name,
            "totals the order"
        );
    });
}

#[gpui::test]
fn paste_and_undo_edit_the_focused_test_search_field(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, true);
    let (owner, mut visual) = arrange(&fixture, TestScene::WindowResults, cx);
    click(&mut visual, "tests-search");
    visual.update(|_, app| app.write_to_clipboard(ClipboardItem::new_string("tax".into())));
    visual.simulate_keystrokes("cmd-v");
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.tests_panel.search.text(), "tax")
    });
    visual.simulate_keystrokes("cmd-z");
    owner.read_with(&visual, |view, _| {
        assert!(view.tests_panel.search.text().is_empty())
    });
}

#[gpui::test]
fn tests_search_ime_bounds_follow_the_painted_field(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, true);
    let (owner, mut visual) = arrange(&fixture, TestScene::WindowResults, cx);
    click(&mut visual, "tests-search");
    mark_search(&owner, &mut visual);
    let field = visual.debug_bounds("tests-search").unwrap();
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            let bounds = view
                .bounds_for_range(0..5, view.input.line_bounds.unwrap(), window, cx)
                .unwrap();
            assert!(field.contains(&bounds.origin) && field.contains(&bounds.bottom_right()));
            assert_eq!(
                view.character_index_for_point(bounds.bottom_right(), window, cx),
                Some(5)
            );
        })
    });
}

#[gpui::test]
fn typing_in_the_editor_leaves_unfocused_test_search_alone(cx: &mut TestAppContext) {
    let (fixture, owner, _) = running_fixture(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    click(&mut visual, "tests-search");
    visual.simulate_input("tax");
    visual.update(|window, app| owner.update(app, |view, cx| view.focus_editor(window, cx)));
    visual.run_until_parked();
    visual.simulate_input("// source ");
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.tests_panel.search.text(), "tax");
        let doc = view.documents.active().unwrap();
        assert!(
            doc.buffer
                .as_ref()
                .unwrap()
                .serialize()
                .starts_with("// source ")
        );
    });
}

fn debug_results(
    fixture: &Fixture,
    cx: &mut TestAppContext,
) -> (Entity<Foundation>, VisualTestContext) {
    crate::test_scenes::prepare_test_debug_menu_fixture(&fixture.project).unwrap();
    let (owner, mut visual) = arrange(fixture, TestScene::WindowFailedOutput, cx);
    owner.update(&mut visual, |view, cx| {
        view.tests.last_runner = Some(tempest_test::RunnerKind::Jest);
        cx.notify();
    });
    visual.run_until_parked();
    (owner, visual)
}

#[gpui::test]
fn the_tests_toolbar_debug_button_debugs_the_selected_test(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, true);
    let (owner, mut visual) = debug_results(&fixture, cx);
    click(&mut visual, "tests-row-3");
    let previous = owner.read_with(&visual, |view, _| view.tests.state.tree.clone());
    click(&mut visual, "tests-debug");
    owner.read_with(&visual, |view, _| {
        let [crate::state::debug::DebugCommand::Launch(request)] = view.debug_commands() else {
            panic!("expected one debug launch: {:?}", view.debug_commands());
        };
        assert_eq!(&request.args[2..4], ["-t", "^pricing totals the order$"]);
        assert!(view.dock.showing(ToolWindowId::Debug));
        assert_eq!(view.tests.state.tree, previous);
    });
}

#[gpui::test]
fn the_tests_toolbar_debugs_the_second_same_named_suite(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, true);
    crate::test_scenes::prepare_test_debug_menu_fixture(&fixture.project).unwrap();
    let (owner, mut visual) = arrange(&fixture, TestScene::WindowEmpty, cx);
    let file = fixture.project.join(RESULTS_FILE);
    let source = "describe('math', () => { test('adds', () => {}); });\n\
                  describe('math', () => { test('subtracts', () => {}); });\n";
    fs::write(&file, source).unwrap();
    owner.update(&mut visual, |view, cx| {
        view.tests.last_runner = Some(tempest_test::RunnerKind::Jest);
        view.tests.state.expect_listing(&file, 1);
        assert!(view.tests.state.set_listed(
            &file,
            1,
            tempest_test::list_tests_for(tempest_test::RunnerKind::Jest, &file, source),
        ));
        cx.notify();
    });
    visual.run_until_parked();
    owner.update(&mut visual, |view, cx| {
        let tree = view.tests.state.visible_rows_mut();
        let key = tree
            .rows()
            .iter()
            .find(|row| {
                let value = tree.get(&row.key).unwrap();
                value.name == "math" && value.line == Some(2)
            })
            .expect("second math suite is visible")
            .key
            .clone();
        tree.select(Some(key));
        cx.notify();
    });
    visual.run_until_parked();
    owner.read_with(&visual, |view, _| {
        let tree = view.tests.state.visible_rows();
        let row = tree.get(tree.selected().unwrap()).unwrap();
        assert_eq!((row.name.as_str(), row.line), ("math", Some(2)));
    });
    click(&mut visual, "tests-debug");
    owner.read_with(&visual, |view, _| {
        let [crate::state::debug::DebugCommand::Launch(request)] = view.debug_commands() else {
            panic!("expected one debug launch: {:?}", view.debug_commands());
        };
        assert!(
            request
                .args
                .windows(2)
                .any(|args| args == ["-t", "^math subtracts$"]),
            "unexpected launch args: {:?}",
            request.args
        );
    });
}

#[gpui::test]
fn installing_a_runner_enables_debug_for_the_existing_selection(cx: &mut TestAppContext) {
    runner_installation_enables_debug(cx, false);
}

#[gpui::test]
fn a_package_manifest_change_refreshes_debug_for_the_existing_selection(cx: &mut TestAppContext) {
    runner_installation_enables_debug(cx, true);
}

fn runner_installation_enables_debug(cx: &mut TestAppContext, manifest_changed: bool) {
    let fixture = Fixture::new(cx, true);
    fs::write(
        fixture.project.join("package.json"),
        r#"{"devDependencies":{"jest":"30"}}"#,
    )
    .unwrap();
    let (owner, mut visual) = arrange(&fixture, TestScene::WindowFailedOutput, cx);
    owner.update(&mut visual, |view, cx| {
        view.tests.last_runner = Some(tempest_test::RunnerKind::Jest);
        cx.notify();
    });
    visual.run_until_parked();
    click(&mut visual, "tests-row-3");
    let file = fixture.project.join(RESULTS_FILE);
    let reason = |visual: &VisualTestContext| {
        owner.read_with(visual, |view, _| {
            view.test_debug_disabled_reason(&file, view.tests.last_runner)
        })
    };
    assert_eq!(
        reason(&visual),
        Some("The runner entry is missing or the runner is outside the project"),
    );
    crate::test_scenes::prepare_test_debug_menu_fixture(&fixture.project).unwrap();
    if manifest_changed {
        owner.update(&mut visual, |view, cx| {
            view.project.as_ref().unwrap().update(cx, |tree, cx| {
                tree.handle_watch_event(
                    Ok(tempest_project::ProjectEvent::Changes(vec![
                        tempest_project::ProjectChange {
                            path: "package.json".into(),
                            kind: tempest_project::ChangeKind::Changed,
                        },
                    ])),
                    cx,
                );
            });
        });
    } else {
        owner.update(&mut visual, |_, cx| cx.notify());
        visual.run_until_parked();
        visual
            .executor()
            .advance_clock(std::time::Duration::from_secs(2));
    }
    visual.run_until_parked();
    assert_eq!(reason(&visual), None);
    click(&mut visual, "tests-debug");
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.debug_commands().len(), 1)
    });
}

#[gpui::test]
fn test_debug_revalidates_the_cached_runner_entry_at_launch(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, true);
    let (owner, mut visual) = debug_results(&fixture, cx);
    assert!(owner.read_with(&visual, |view, _| {
        view.test_debug_disabled_reason(&fixture.project.join(RESULTS_FILE), view.tests.last_runner)
            .is_none()
    }));
    fs::remove_file(fixture.project.join("node_modules/jest/package.json")).unwrap();
    assert!(
        owner.read_with(&visual, |view, _| {
            view.test_debug_disabled_reason(
                &fixture.project.join(RESULTS_FILE),
                view.tests.last_runner,
            )
            .is_none()
        }),
        "availability should come from the cached lookup"
    );
    click(&mut visual, "tests-debug");
    owner.read_with(&visual, |view, _| assert!(view.debug_commands().is_empty()));
}

#[gpui::test]
fn the_debug_button_is_disabled_while_a_session_is_live(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, true);
    let (owner, mut visual) = debug_results(&fixture, cx);
    click(&mut visual, "tests-debug");
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            view.toggle_tool_window(ToolWindowId::Tests, window, cx)
        });
    });
    visual.run_until_parked();
    owner.read_with(&visual, |view, _| {
        assert_eq!(
            view.tooltips.content_for("tests-debug").unwrap().lines(),
            ["A debug session is already active"]
        );
    });
    click(&mut visual, "tests-debug");
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.debug_commands().len(), 1);
        assert!(view.dock.showing(ToolWindowId::Tests));
    });
}

#[gpui::test]
fn the_tests_toolbar_debugs_a_result_from_an_earlier_package(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, true);
    let (owner, mut visual) = debug_results(&fixture, cx);
    let package_dir = fixture.project.join("other-package");
    fs::create_dir(&package_dir).unwrap();
    fs::write(
        package_dir.join("package.json"),
        r#"{"devDependencies":{"vitest":"5"}}"#,
    )
    .unwrap();
    let other_file = package_dir.join("other.test.js");
    fs::write(&other_file, "test('other', () => {});\n").unwrap();
    owner.update(&mut visual, |view, cx| {
        view.tests.last_runner = Some(tempest_test::RunnerKind::Vitest);
        let epoch = view.tests.state.begin(LastRun {
            package_dir,
            scope: Scope::File(other_file.clone()),
            options: Default::default(),
            coverage: false,
        });
        view.update_test_run(
            epoch,
            Ok(TestEvent::Started {
                file: other_file,
                names: vec!["other".into()],
            }),
            cx,
        );
        view.tests.state.stop();
        cx.notify();
    });
    visual.run_until_parked();
    click(&mut visual, "tests-debug");
    owner.read_with(&visual, |view, _| {
        let [crate::state::debug::DebugCommand::Launch(request)] = view.debug_commands() else {
            panic!(
                "expected a launch of the selected Jest result: {:?}",
                view.debug_commands()
            );
        };
        assert_eq!(request.cwd, fixture.project);
        assert_eq!(
            &request.args[2..4],
            ["-t", "^pricing rounds fractional tax$"]
        );
    });
}

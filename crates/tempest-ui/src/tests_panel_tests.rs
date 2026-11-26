use std::{fs, os::unix::fs::symlink};

use gpui::{Entity, MouseButton, MouseDownEvent, MouseUpEvent, TestAppContext, VisualTestContext};
use tempest_test::{NodeKind, Scope, Status, TestEvent, TestNode, TestReport};

use crate::{
    foundation::Foundation,
    run_tests::Fixture,
    state::{dock::ToolWindowId, scenes::TestScene, test_runs::LastRun, theme::Appearance},
    test_scenes::{RESULTS_FILE, RESULTS_SOURCE},
    theme_adapter::ThemeAdapter,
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
        assert!(!view.dock.visible);
        view.run_tests(Scope::File(fixture.project.join(RESULTS_FILE)), cx)
            .unwrap();
    });
    cx.run_until_parked();
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    assert!(visual.debug_bounds("dock-tab-tests").is_some());
    assert!(visual.debug_bounds("tests-tree").is_some());
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.dock.active, ToolWindowId::Tests);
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
    click(&mut visual, "tests-failure-location-0");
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
                    "tests-failure-location-0",
                    "tests-console",
                ][..],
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

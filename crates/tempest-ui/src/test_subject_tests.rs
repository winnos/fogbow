use std::fs;

use gpui::{Entity, TestAppContext, VisualTestContext};

use crate::{
    foundation::Foundation,
    run_tests::Fixture,
    state::{actions::ActionId, popup::Mode, scenes::TestScene, theme::Appearance},
    test_scenes::{
        RESULTS_FILE, RESULTS_SOURCE, SUBJECT_FILE, SUBJECT_SOURCE, SUBJECT_SPEC_FILE,
        SUBJECT_SPEC_SOURCE,
    },
    theme_adapter::ThemeAdapter,
};

fn open(
    fixture: &Fixture,
    name: &str,
    cx: &mut TestAppContext,
) -> (Entity<Foundation>, VisualTestContext) {
    let owner = fixture.view(cx);
    owner.update(cx, |view, cx| {
        view.open_document(fixture.project.join(name), cx);
    });
    cx.run_until_parked();
    let visual = VisualTestContext::from_window(fixture.window.into(), cx);
    assert_active(
        &owner,
        &visual,
        std::path::Path::new(name)
            .file_name()
            .unwrap()
            .to_str()
            .unwrap(),
    );
    (owner, visual)
}

fn assert_active(owner: &Entity<Foundation>, visual: &VisualTestContext, name: &str) {
    owner.read_with(visual, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.name(), name);
        assert!(doc.buffer.is_some());
    });
}

fn math_pair(fixture: &Fixture) {
    fs::write(
        fixture.project.join("math.ts"),
        "export const square = (n: number) => n * n;",
    )
    .unwrap();
    fs::write(
        fixture.project.join("math.test.ts"),
        "test('squares a number', () => {});",
    )
    .unwrap();
}

#[gpui::test]
fn shift_cmd_t_opens_the_single_counterpart(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, true);
    math_pair(&fixture);
    let (owner, mut visual) = open(&fixture, "math.ts", cx);
    visual.simulate_keystrokes("shift-cmd-t");
    visual.run_until_parked();
    assert_active(&owner, &visual, "math.test.ts");
    assert!(visual.debug_bounds("picker-panel").is_none());
}

#[gpui::test]
fn shift_cmd_t_from_the_test_returns_to_the_subject(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, true);
    math_pair(&fixture);
    let (owner, mut visual) = open(&fixture, "math.test.ts", cx);
    visual.simulate_keystrokes("shift-cmd-t");
    visual.run_until_parked();
    assert_active(&owner, &visual, "math.ts");
    assert!(visual.debug_bounds("picker-panel").is_none());
}

#[gpui::test]
fn several_counterparts_open_a_chooser_and_enter_opens_the_pick(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, true);
    math_pair(&fixture);
    fs::create_dir(fixture.project.join("__tests__")).unwrap();
    fs::write(
        fixture.project.join("__tests__/math.ts"),
        "test('handles zero', () => {});",
    )
    .unwrap();
    let (owner, mut visual) = open(&fixture, "math.ts", cx);

    visual.simulate_keystrokes("shift-cmd-t");
    visual.run_until_parked();
    assert_active(&owner, &visual, "math.ts");
    owner.read_with(&visual, |view, _| {
        let popup = view.popup.as_ref().unwrap();
        assert_eq!(popup.state.mode, Mode::ListOnly);
        assert_eq!(popup.state.items[0].text, "math.test.ts");
        assert_eq!(popup.state.items[1].text, "__tests__/math.ts");
        assert!(view.line_input.is_none());
    });
    assert!(visual.debug_bounds("picker-row-1").is_some());

    visual.simulate_keystrokes("down enter");
    visual.run_until_parked();
    owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.path, fixture.project.join("__tests__/math.ts"));
        assert!(doc.buffer.is_some());
        assert!(view.popup.is_none());
        assert!(view.editor_focused());
    });
}

#[gpui::test]
fn no_counterpart_shows_a_status_message(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, true);
    fs::write(fixture.project.join("math.ts"), "export const zero = 0;").unwrap();
    fs::create_dir(fixture.project.join("math.test.ts")).unwrap();
    let (owner, mut visual) = open(&fixture, "math.ts", cx);
    visual.simulate_keystrokes("shift-cmd-t");
    visual.run_until_parked();
    assert_active(&owner, &visual, "math.ts");
    assert!(visual.debug_bounds("test-subject-status").is_some());
    assert!(visual.debug_bounds("picker-panel").is_none());
    owner.read_with(&visual, |view, _| {
        assert_eq!(
            view.test_subject_status(),
            Some("No matching test or subject found")
        );
    });
}

#[gpui::test]
fn a_subject_does_not_open_a_test_outside_the_project(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, true);
    let outside = fixture
        .project
        .parent()
        .unwrap()
        .join("__tests__/project/src");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("math.spec.ts"), "test('outside', () => {});").unwrap();
    fs::create_dir(fixture.project.join("src")).unwrap();
    fs::write(
        fixture.project.join("src/math.ts"),
        "export const zero = 0;",
    )
    .unwrap();
    let (owner, mut visual) = open(&fixture, "src/math.ts", cx);
    visual.simulate_keystrokes("shift-cmd-t");
    visual.run_until_parked();
    assert_active(&owner, &visual, "math.ts");
    assert!(visual.debug_bounds("test-subject-status").is_some());

    let tests = fixture.project.join("__tests__/src");
    fs::create_dir_all(&tests).unwrap();
    fs::write(tests.join("math.spec.ts"), "test('inside', () => {});").unwrap();
    visual.simulate_keystrokes("shift-cmd-t");
    visual.run_until_parked();
    owner.read_with(&visual, |view, _| {
        assert_eq!(
            view.documents.active().unwrap().path,
            tests.join("math.spec.ts")
        );
    });
}

#[gpui::test]
fn a_test_does_not_open_a_symlinked_subject_outside_the_project(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, true);
    let outside = fixture.project.parent().unwrap().join("math.ts");
    let subject = fixture.project.join("math.ts");
    fs::write(&outside, "export const zero = 0;").unwrap();
    std::os::unix::fs::symlink(&outside, &subject).unwrap();
    fs::write(
        fixture.project.join("math.test.ts"),
        "test('inside', () => {});",
    )
    .unwrap();
    let (owner, mut visual) = open(&fixture, "math.test.ts", cx);
    visual.simulate_keystrokes("shift-cmd-t");
    visual.run_until_parked();
    assert_active(&owner, &visual, "math.test.ts");
    assert!(visual.debug_bounds("test-subject-status").is_some());

    fs::remove_file(&subject).unwrap();
    fs::write(&subject, "export const zero = 0;").unwrap();
    visual.simulate_keystrokes("shift-cmd-t");
    visual.run_until_parked();
    assert_active(&owner, &visual, "math.ts");
}

#[gpui::test]
fn the_action_is_disabled_without_a_script_document(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, true);
    let spec = ActionId::GoToTestOrSubject.spec();
    assert!(
        !fixture
            .view(cx)
            .read_with(cx, |view, _| spec.enabled(&view.action_context(), true))
    );
    fs::write(fixture.project.join("math.json"), "{}").unwrap();
    let (owner, mut visual) = open(&fixture, "math.json", cx);
    assert!(!owner.read_with(&visual, |view, _| {
        spec.enabled(&view.action_context(), true)
    }));
    visual.simulate_keystrokes("shift-cmd-t");
    visual.run_until_parked();
    assert!(visual.debug_bounds("test-subject-status").is_none());
    assert!(visual.debug_bounds("picker-panel").is_none());
}

#[gpui::test]
fn test_subject_chooser_scene_arranges_and_paints_in_both_themes(cx: &mut TestAppContext) {
    for theme in [Appearance::Dark, Appearance::Light] {
        let fixture = Fixture::new(cx, true);
        for (file, source) in [
            (SUBJECT_FILE, SUBJECT_SOURCE),
            (RESULTS_FILE, RESULTS_SOURCE),
            (SUBJECT_SPEC_FILE, SUBJECT_SPEC_SOURCE),
        ] {
            fs::write(fixture.project.join(file), source).unwrap();
        }
        cx.update(|app| app.set_global(ThemeAdapter::new(theme)));
        let owner = fixture.view(cx);
        let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
        for _ in 0..3 {
            visual.update(|window, app| {
                owner.update(app, |view, cx| {
                    view.arrange_test_scene(
                        TestScene::SubjectChooser,
                        &fixture.project,
                        window,
                        cx,
                    );
                });
            });
            visual.run_until_parked();
        }
        assert!(owner.read_with(&visual, |view, _| {
            view.test_scene_ready(TestScene::SubjectChooser)
        }));
        assert_active(&owner, &visual, SUBJECT_FILE);
        assert!(visual.debug_bounds("picker-row-0").is_some(), "{theme:?}");
        assert!(visual.debug_bounds("picker-row-1").is_some(), "{theme:?}");
    }
}

#[gpui::test]
fn a_test_with_two_subjects_lists_the_same_extension_first_and_escape_stays(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx, true);
    math_pair(&fixture);
    fs::write(fixture.project.join("math.js"), "export const square = 0;").unwrap();
    let (owner, mut visual) = open(&fixture, "math.test.ts", cx);
    visual.simulate_keystrokes("shift-cmd-t");
    visual.run_until_parked();
    owner.read_with(&visual, |view, _| {
        let items = &view.popup.as_ref().unwrap().state.items;
        assert_eq!(
            items
                .iter()
                .map(|item| item.text.as_str())
                .collect::<Vec<_>>(),
            ["math.ts", "math.js"]
        );
    });
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    assert_active(&owner, &visual, "math.test.ts");
    assert!(owner.read_with(&visual, |view, _| view.popup.is_none()));
    visual.simulate_keystrokes("shift-cmd-t");
    visual.run_until_parked();
    visual.simulate_keystrokes("down enter");
    visual.run_until_parked();
    assert_active(&owner, &visual, "math.js");
}

use std::{cell::Cell, fs, path::Path};

use gpui::{
    Entity, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, TestAppContext, VisualTestContext,
};
use tempest_test::{Coverage, FileCoverage, LineHits, RunnerKind, Scope};

use crate::{
    actions,
    coverage_window::line_text,
    foundation::Foundation,
    state::{
        coverage::CoverageResult,
        dock::{Side, ToolWindowId},
        theme::Appearance,
    },
    theme_adapter::ThemeAdapter,
};

thread_local! {
    static ROWS: Cell<usize> = const { Cell::new(0) };
}

pub(crate) fn observe_rows(count: usize) {
    ROWS.set(ROWS.get() + count);
}

#[cfg(target_os = "macos")]
pub(crate) fn ui_text_width(
    text: &'static str,
    window: &gpui::Window,
    a: &ThemeAdapter,
) -> gpui::Pixels {
    use crate::theme_adapter::{color, length};
    use gpui::TextRun;

    let style = &a.scales.typography.ui_md;
    window
        .text_system()
        .shape_line(
            text.into(),
            length(style.size),
            &[TextRun {
                len: text.len(),
                font: a.font(false, style, false),
                color: color(a.theme.color.text_primary),
                background_color: None,
                underline: None,
                strikethrough: None,
            }],
            None,
        )
        .width
}

fn setup(cx: &mut TestAppContext) -> (Entity<Foundation>, VisualTestContext) {
    cx.update(|app| {
        gpui_component::init(app);
        app.set_global(ThemeAdapter::new(Appearance::Dark));
        crate::theme_adapter::register_fonts(app);
    });
    let window = cx.add_window(|window, cx| Foundation::new(window, cx));
    let owner = window.root(cx).unwrap();
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    visual.update(|window, cx| window.dispatch_action(Box::new(actions::Coverage), cx));
    visual.run_until_parked();
    (owner, visual)
}

fn result(
    root: &Path,
    files: impl IntoIterator<Item = (&'static str, &'static [u64])>,
    complete: bool,
) -> CoverageResult {
    CoverageResult::collect(
        root,
        Coverage {
            files: files
                .into_iter()
                .map(|(name, hits)| FileCoverage {
                    path: root.join(name),
                    lines: hits
                        .iter()
                        .enumerate()
                        .map(|(i, &hits)| LineHits {
                            line: i as u32 + 1,
                            hits,
                        })
                        .collect(),
                    branches: Vec::new(),
                })
                .collect(),
            complete,
        },
    )
}

fn publish(owner: &Entity<Foundation>, visual: &mut VisualTestContext, result: CoverageResult) {
    owner.update(visual, |view, cx| {
        view.tests
            .state
            .coverage
            .replace(result, RunnerKind::Jest, &Scope::All);
        cx.notify();
    });
    visual.run_until_parked();
}

#[gpui::test]
fn the_coverage_window_defaults_to_the_right_dock(cx: &mut TestAppContext) {
    let (owner, mut visual) = setup(cx);
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.dock.side_of(ToolWindowId::Coverage), Side::Right);
        assert!(view.dock.showing(ToolWindowId::Coverage));
        assert!(view.tool_window_focused(ToolWindowId::Coverage));
    });
    assert!(visual.debug_bounds("dock-tab-coverage").is_some());
    assert!(visual.debug_bounds("dock-tab-npm-scripts").is_some());
}

#[gpui::test]
fn the_empty_state_shows_its_message(cx: &mut TestAppContext) {
    let (_, mut visual) = setup(cx);
    assert!(visual.debug_bounds("coverage-window").is_some());
    assert!(visual.debug_bounds("dock-empty").is_some());
}

#[gpui::test]
fn rows_are_folders_first_with_weighted_percentages(cx: &mut TestAppContext) {
    let (owner, mut visual) = setup(cx);
    publish(
        &owner,
        &mut visual,
        result(
            Path::new("/coverage-project"),
            [
                ("aa.js", &[1, 0][..]),
                ("src/b.js", &[1][..]),
                ("src/c.js", &[0, 0, 0][..]),
            ],
            true,
        ),
    );
    assert!(visual.debug_bounds("coverage-toggle-0").is_some());
    owner.read_with(&visual, |view, _| {
        let coverage = &view.tests.state.coverage;
        assert_eq!(line_text(coverage.folders.folders["src"].totals), "25%");
    });
    assert!(visual.debug_bounds("coverage-row-2").is_none());
}

#[gpui::test]
fn only_visible_rows_are_rendered_for_20000_files(cx: &mut TestAppContext) {
    let (owner, mut visual) = setup(cx);
    let root = Path::new("/coverage-project");
    let result = CoverageResult::collect(
        root,
        Coverage {
            files: (0..20_000)
                .map(|i| FileCoverage {
                    path: root.join(format!("file-{i:05}.ts")),
                    lines: vec![LineHits { line: 1, hits: 1 }],
                    branches: Vec::new(),
                })
                .collect(),
            complete: true,
        },
    );
    ROWS.set(0);
    publish(&owner, &mut visual, result);
    assert!(visual.debug_bounds("coverage-row-0").is_some());
    assert!((1..200).contains(&ROWS.get()));
    assert!(visual.debug_bounds("coverage-row-19999").is_none());
}

#[gpui::test]
fn enter_and_double_click_open_the_file(cx: &mut TestAppContext) {
    let (owner, mut visual) = setup(cx);
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let a = root.join("a.js");
    let b = root.join("b.js");
    fs::write(&a, "const a = 1;").unwrap();
    fs::write(&b, "const b = 2;").unwrap();
    publish(
        &owner,
        &mut visual,
        result(&root, [("a.js", &[1][..]), ("b.js", &[1][..])], true),
    );
    visual.simulate_keystrokes("down enter");
    visual.run_until_parked();
    assert_eq!(
        owner.read_with(&visual, |view, _| view
            .documents
            .active()
            .unwrap()
            .path
            .clone()),
        a
    );
    let position = visual.debug_bounds("coverage-row-1").unwrap().center();
    visual.simulate_event(MouseDownEvent {
        button: MouseButton::Left,
        position,
        modifiers: Modifiers::default(),
        click_count: 2,
        first_mouse: false,
    });
    visual.simulate_event(MouseUpEvent {
        button: MouseButton::Left,
        position,
        modifiers: Modifiers::default(),
        click_count: 2,
    });
    visual.run_until_parked();
    assert_eq!(
        owner.read_with(&visual, |view, _| view
            .documents
            .active()
            .unwrap()
            .path
            .clone()),
        b
    );
}

#[gpui::test]
fn close_clears_coverage_and_hides_the_gutter_lane(cx: &mut TestAppContext) {
    let (owner, mut visual) = setup(cx);
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    fs::write(root.join("a.js"), "const a = 1;").unwrap();
    publish(
        &owner,
        &mut visual,
        result(&root, [("a.js", &[1][..])], true),
    );
    visual.simulate_keystrokes("down enter");
    visual.run_until_parked();
    owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        assert!(view.tests.state.coverage.files.contains_key(&doc.path));
    });
    let close = visual.debug_bounds("coverage-close").unwrap().center();
    visual.simulate_click(close, Modifiers::default());
    visual.run_until_parked();
    owner.read_with(&visual, |view, _| {
        assert!(view.tests.state.coverage.files.is_empty());
        assert!(!view.dock.showing(ToolWindowId::Coverage));
        assert!(
            view.coverage_marks(view.documents.active().unwrap())
                .is_none()
        );
    });
}

#[test]
fn the_name_column_gets_the_remaining_width_at_the_default_dock_width() {
    #[cfg(target_os = "macos")]
    let mut cx = crate::test_support::native_text_context();
    #[cfg(not(target_os = "macos"))]
    let mut cx = TestAppContext::build(gpui::TestDispatcher::new(0), None);
    let (owner, mut visual) = setup(&mut cx);
    publish(
        &owner,
        &mut visual,
        result(
            Path::new("/coverage-project"),
            [(
                "a-deliberately-long-name-that-does-not-fit-in-the-coverage-name-column.js",
                &[1][..],
            )],
            true,
        ),
    );
    let panel = visual.debug_bounds("coverage-window").unwrap();
    let name = visual.debug_bounds("coverage-name-0").unwrap();
    let lines = visual.debug_bounds("coverage-lines").unwrap();
    let branches = visual.debug_bounds("coverage-branches").unwrap();
    assert_eq!(
        f32::from(visual.debug_bounds("dock-right").unwrap().size.width),
        248.
    );
    assert!(panel.left() < name.left() && name.right() < lines.left());
    assert!(lines.right() < branches.left() && branches.right() < panel.right());
    assert!(
        name.size.width > lines.size.width + branches.size.width,
        "Name is {} wide, Lines and Branches total {}",
        name.size.width,
        lines.size.width + branches.size.width
    );
    owner.read_with(&visual, |_, cx| {
        let metric = &cx.global::<ThemeAdapter>().scales.metric;
        assert_eq!(
            f32::from(lines.size.width),
            metric.coverage_lines_column_width
        );
        assert_eq!(
            f32::from(branches.size.width),
            metric.coverage_branches_column_width
        );
    });
    #[cfg(target_os = "macos")]
    {
        use crate::theme_adapter::length;

        let headers = [
            ("Lines", "coverage-lines-header"),
            ("Branches", "coverage-branches-header"),
        ]
        .map(|(label, selector)| (label, visual.debug_bounds(selector).unwrap().size.width));
        visual.update(|window, cx| {
            let a = cx.global::<ThemeAdapter>();
            assert!(
                ui_text_width("100%", window, a)
                    <= length(a.scales.metric.coverage_lines_column_width)
            );
            let clipped: Vec<_> = headers
                .into_iter()
                .filter_map(|(label, available)| {
                    let needed = ui_text_width(label, window, a);
                    (needed > available).then_some((label, needed, available))
                })
                .collect();
            assert!(
                clipped.is_empty(),
                "coverage metric headers are clipped: {clipped:?}"
            );
        });
    }
}

#[gpui::test]
fn an_incomplete_result_shows_the_note(cx: &mut TestAppContext) {
    let (owner, mut visual) = setup(cx);
    publish(
        &owner,
        &mut visual,
        result(Path::new("/coverage-project"), [("a.js", &[1][..])], false),
    );
    assert!(visual.debug_bounds("coverage-incomplete").is_some());
}

#[gpui::test]
fn a_running_coverage_run_keeps_the_previous_rows(cx: &mut TestAppContext) {
    let (owner, mut visual) = setup(cx);
    publish(
        &owner,
        &mut visual,
        result(Path::new("/coverage-project"), [("a.js", &[1][..])], true),
    );
    owner.update(&mut visual, |view, cx| {
        view.tests.state.coverage.running = true;
        cx.notify();
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("coverage-running").is_some());
    assert!(visual.debug_bounds("coverage-row-0").is_some());
}

#[gpui::test]
fn left_and_right_collapse_and_expand_a_folder(cx: &mut TestAppContext) {
    let (owner, mut visual) = setup(cx);
    publish(
        &owner,
        &mut visual,
        result(
            Path::new("/coverage-project"),
            [("src/a.js", &[1][..]), ("src/b.js", &[1][..])],
            true,
        ),
    );
    assert!(visual.debug_bounds("coverage-row-1").is_none());
    visual.simulate_keystrokes("down right");
    visual.run_until_parked();
    assert!(visual.debug_bounds("coverage-row-2").is_some());
    visual.simulate_keystrokes("left");
    visual.run_until_parked();
    assert!(visual.debug_bounds("coverage-row-1").is_none());
}

#[gpui::test]
fn an_empty_coverage_rerun_replaces_the_rows_with_the_empty_state(cx: &mut TestAppContext) {
    let (owner, mut visual) = setup(cx);
    let root = Path::new("/coverage-project");
    publish(
        &owner,
        &mut visual,
        result(root, [("a.js", &[1][..])], true),
    );
    assert!(visual.debug_bounds("coverage-row-0").is_some());
    assert!(visual.debug_bounds("dock-empty").is_none());
    publish(&owner, &mut visual, result(root, [], true));
    assert!(visual.debug_bounds("coverage-row-0").is_none());
    assert!(visual.debug_bounds("dock-empty").is_some());
    assert!(visual.debug_bounds("coverage-incomplete").is_none());
    owner.read_with(&visual, |view, _| {
        assert_eq!(
            view.tests.state.coverage.folders.totals.line_percent(),
            None
        );
    });
}

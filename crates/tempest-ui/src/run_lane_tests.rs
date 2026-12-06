use std::{cell::RefCell, collections::BTreeMap, fs, sync::Arc};

use gpui::{Bounds, Entity, EntityInputHandler, Pixels, TestAppContext, VisualTestContext, point};
use tempest_test::{RunnerKind, Status, list_tests_for};

use crate::{
    foundation::Foundation,
    git_gutter_tests::{click, marker_center},
    input::tests::state,
    run_tests::Fixture,
    state::{
        diagnostics::{Diagnostic, Severity},
        git_markers::{ChangeKind, Marker},
        scenes::TestScene,
        theme::Appearance,
    },
    test_scenes::{GUTTER_FILE, GUTTER_SOURCE},
    theme_adapter::{ThemeAdapter, length},
};

#[derive(Clone, Copy)]
pub(crate) struct RowPaint {
    pub numbers: Bounds<Pixels>,
    pub number_right: Pixels,
    pub run: Bounds<Pixels>,
    pub fold: Bounds<Pixels>,
    pub text_left: Pixels,
    pub chevron: bool,
    pub diagnostic: bool,
    pub breakpoint: bool,
}

#[derive(Default)]
pub(crate) struct Paint {
    rows: BTreeMap<usize, RowPaint>,
    pub icons: BTreeMap<usize, (Status, &'static str, Bounds<Pixels>)>,
}

thread_local! {
    static PAINT: RefCell<Option<Paint>> = const { RefCell::new(None) };
}

pub(crate) fn observe_row(row: usize, observed: RowPaint) {
    PAINT.with(|paint| {
        if let Some(paint) = paint.borrow_mut().as_mut() {
            paint.rows.insert(row, observed);
        }
    });
}

pub(crate) fn observe_run_icon(
    row: usize,
    status: Status,
    icon: &'static str,
    bounds: Bounds<Pixels>,
) {
    PAINT.with(|paint| {
        if let Some(paint) = paint.borrow_mut().as_mut() {
            paint.icons.insert(row, (status, icon, bounds));
        }
    });
}

pub(crate) fn paint(visual: &mut VisualTestContext) -> Paint {
    PAINT.with(|paint| paint.replace(Some(Paint::default())));
    visual.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });
    PAINT.with(|paint| paint.take().unwrap())
}

fn setup(
    cx: &mut TestAppContext,
) -> (
    crate::git_test_support::Fixture,
    Entity<Foundation>,
    VisualTestContext,
) {
    let head = GUTTER_SOURCE.replace("checkout", "old checkout");
    let (fixture, owner, mut visual) = crate::git_gutter_tests::setup(cx, &head, GUTTER_SOURCE);
    fixture.commit_file(GUTTER_FILE, &head);
    let path = fixture.root.join(GUTTER_FILE);
    fs::write(&path, GUTTER_SOURCE).unwrap();
    owner.update(&mut visual, |view, cx| view.open_document(path.clone(), cx));
    visual.run_until_parked();
    owner.update(&mut visual, |view, cx| {
        let id = view.documents.active.unwrap();
        let doc = view.documents.get_mut(id).unwrap();
        view.tests.state.expect_listing(&path, doc.version);
        assert!(view.tests.state.set_listed(
            &path,
            doc.version,
            list_tests_for(RunnerKind::Vitest, &path, GUTTER_SOURCE),
        ));
        doc.changes.publish(
            doc.changes.generation,
            vec![Marker {
                rows: 0..1,
                kind: ChangeKind::Modified,
                staged: false,
            }],
        );
        doc.diagnostics.entries = Arc::new(vec![Diagnostic {
            server: tempest_lsp::lifecycle::ServerId(0),
            range: 10..18,
            severity: Severity::Warning,
            unnecessary: false,
            deprecated: false,
            source: None,
            code: None,
            message: "Review the checkout cases.".into(),
        }]);
        doc.diagnostics.revision += 1;
        cx.notify();
    });
    (fixture, owner, visual)
}

#[gpui::test]
fn the_chevron_strip_is_unchanged_with_the_run_lane_and_every_marker_on_one_row(
    cx: &mut TestAppContext,
) {
    let (_fixture, owner, mut visual) = setup(cx);
    visual.simulate_keystrokes("alt-cmd-[");
    visual.run_until_parked();
    owner.update(&mut visual, |view, cx| view.toggle_breakpoint_at(0, cx));
    let test = paint(&mut visual);
    let row = test.rows[&0];
    let marker = marker_center(&mut visual, 0);
    assert!(row.breakpoint && row.diagnostic && row.chevron);
    assert!(row.run.contains(&test.icons[&0].2.center()));
    assert!(row.run.right() <= marker.x && marker.x < row.fold.origin.x);

    owner.update(&mut visual, |view, cx| {
        let path = view.documents.active().unwrap().path.with_file_name("a.ts");
        view.open_document(path, cx);
    });
    visual.run_until_parked();
    visual.simulate_keystrokes("alt-cmd-[");
    visual.run_until_parked();
    let plain = paint(&mut visual).rows[&0];
    assert!(plain.chevron);
    assert_eq!(row.fold.size, plain.fold.size);
    assert_eq!(
        row.fold.origin.x - row.text_left,
        plain.fold.origin.x - plain.text_left,
    );
    assert_eq!(row.fold.origin.y, plain.fold.origin.y);
    assert_eq!(row.text_left - plain.text_left, row.run.size.width);
}

#[gpui::test]
fn gutter_hit_rects_are_pairwise_disjoint_in_a_test_file(cx: &mut TestAppContext) {
    let (_fixture, owner, mut visual) = setup(cx);
    visual.update(|_, cx| {
        let a = cx.global::<ThemeAdapter>();
        owner.read_with(cx, |view, _| {
            let doc = view.documents.active().unwrap();
            let hits = view.gutter_lanes(Some(doc), 10, 8., a).hits(true);
            let ranges = [hits.breakpoint, hits.run, hits.change, hits.fold];
            for (i, range) in ranges.iter().enumerate() {
                assert!(!range.is_empty());
                for next in &ranges[i + 1..] {
                    assert!(range.end <= next.start);
                }
            }
        });
    });
}

#[gpui::test]
fn a_press_on_the_run_icon_opens_the_run_menu_and_nothing_else(cx: &mut TestAppContext) {
    let (_fixture, owner, mut visual) = setup(cx);
    let before = state(&owner, &visual);
    let at = paint(&mut visual).icons[&0].2.center();
    click(&mut visual, at);
    assert_eq!(state(&owner, &visual), before);
    owner.read_with(&visual, |view, _| {
        assert!(view.tests.menu_target.is_some());
        let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].title(), "Run 'checkout'");
        assert!(!rows[0].enabled);
        assert_eq!(rows[1].title(), "Debug 'checkout'");
        assert!(!rows[1].enabled);
        assert!(view.hunk_popup.is_none());
        let doc = view.documents.active().unwrap();
        assert!(doc.folds.iter().next().is_none() && doc.breakpoints.rows().is_empty());
    });
}

#[gpui::test]
fn a_press_on_the_change_lane_beside_the_run_lane_opens_the_hunk_popup_only(
    cx: &mut TestAppContext,
) {
    let (_fixture, owner, mut visual) = setup(cx);
    let before = state(&owner, &visual);
    let at = marker_center(&mut visual, 0);
    click(&mut visual, at);
    assert_eq!(state(&owner, &visual), before);
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.hunk_popup.as_ref().unwrap().press.row, 0);
        assert!(view.menu.is_none() && view.tests.menu_target.is_none());
        let doc = view.documents.active().unwrap();
        assert!(doc.folds.iter().next().is_none() && doc.breakpoints.rows().is_empty());
    });
}

#[gpui::test]
fn a_press_on_the_number_column_still_toggles_a_breakpoint_in_a_test_file(cx: &mut TestAppContext) {
    let (_fixture, owner, mut visual) = setup(cx);
    let before = state(&owner, &visual);
    let number = paint(&mut visual).rows[&0].numbers;
    click(
        &mut visual,
        point(number.right() - length(1.), number.center().y),
    );
    assert_eq!(state(&owner, &visual), before);
    owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        assert!(doc.breakpoints.at(0).is_some());
        assert!(doc.folds.iter().next().is_none());
        assert!(view.menu.is_none() && view.hunk_popup.is_none());
    });
}

#[gpui::test]
fn line_numbers_end_at_the_run_lane_in_a_test_file(cx: &mut TestAppContext) {
    let (_fixture, _owner, mut visual) = setup(cx);
    let observed = paint(&mut visual);
    for row in observed.rows.values() {
        assert_eq!(row.number_right, row.run.origin.x);
        assert_eq!(row.numbers.right(), row.run.origin.x);
    }
}

#[gpui::test]
fn the_run_glyph_has_a_gap_after_a_two_digit_line_number(cx: &mut TestAppContext) {
    let (fixture, owner, mut visual) = setup(cx);
    let path = fixture.root.join("long.test.js");
    let source = format!("{}test('last row', () => {{}});\n", "\n".repeat(10));
    fs::write(&path, &source).unwrap();
    owner.update(&mut visual, |view, cx| view.open_document(path.clone(), cx));
    visual.run_until_parked();
    owner.update(&mut visual, |view, cx| {
        let version = view.documents.active().unwrap().version;
        view.tests.state.expect_listing(&path, version);
        assert!(view.tests.state.set_listed(
            &path,
            version,
            list_tests_for(RunnerKind::Vitest, &path, &source),
        ));
        cx.notify();
    });
    let observed = paint(&mut visual);
    let gap = observed.icons[&10].2.origin.x - observed.rows[&10].number_right;
    assert!(
        gap >= length(4.),
        "line number to run glyph gap was {gap:?}"
    );
}

#[gpui::test]
fn ime_bounds_and_click_x_match_the_text_origin_with_the_run_lane(cx: &mut TestAppContext) {
    let (_fixture, owner, mut visual) = setup(cx);
    for text in ["tiế", "tiếng"] {
        visual.update(|window, cx| {
            owner.update(cx, |view, cx| {
                view.replace_and_mark_text_in_range(None, text, None, window, cx)
            });
        });
    }
    let row = paint(&mut visual).rows[&0];
    visual.update(|window, cx| {
        owner.read_with(cx, |view, cx| {
            assert_eq!(view.composition().unwrap().text, "tiếng");
            let (_, bounds) = view.input.bounds.unwrap();
            let ime = view.input_range_bounds(0..5, bounds, window, cx).unwrap();
            assert_eq!(ime.origin.x, row.text_left);
            assert_eq!(
                view.input_index_at(point(row.text_left, ime.center().y), window, cx),
                Some(0),
            );
            assert_eq!(
                view.input_index_at(point(ime.right(), ime.center().y), window, cx),
                Some(5),
            );
        });
    });
    click(&mut visual, row.run.center());
    owner.read_with(&visual, |view, _| {
        assert!(view.composition().is_none());
        assert!(view.tests.menu_target.is_some());
    });
}

#[gpui::test]
fn a_folded_describe_keeps_its_run_icon_and_hidden_rows_paint_none(cx: &mut TestAppContext) {
    let (_fixture, _owner, mut visual) = setup(cx);
    assert!(paint(&mut visual).icons.contains_key(&1));
    visual.simulate_keystrokes("alt-cmd-[");
    visual.run_until_parked();
    let folded = paint(&mut visual);
    assert!(folded.rows[&0].chevron && folded.icons.contains_key(&0));
    assert!(!folded.rows.contains_key(&1) && !folded.icons.contains_key(&1));
    click(&mut visual, folded.rows[&0].fold.center());
    assert!(paint(&mut visual).icons.contains_key(&1));
}

#[gpui::test]
fn the_run_lane_is_reserved_before_discovery_returns(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, true);
    let path = fixture.project.join(GUTTER_FILE);
    fs::write(&path, GUTTER_SOURCE).unwrap();
    let owner = fixture.view(cx);
    owner.update(cx, |view, cx| view.open_document(path.clone(), cx));
    cx.run_until_parked();
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    let before = paint(&mut visual);
    assert!(before.icons.is_empty());
    assert_eq!(before.rows[&0].run.size.width, length(18.));
    owner.update(&mut visual, |view, cx| {
        let version = view.documents.active().unwrap().version;
        view.tests.state.expect_listing(&path, version);
        view.tests.state.set_listed(
            &path,
            version,
            list_tests_for(RunnerKind::Vitest, &path, GUTTER_SOURCE),
        );
        cx.notify();
    });
    let after = paint(&mut visual);
    assert!(after.icons.contains_key(&0));
    assert_eq!(after.rows[&0].text_left, before.rows[&0].text_left);
}

#[gpui::test]
fn a_non_test_file_has_no_run_lane(cx: &mut TestAppContext) {
    let (_fixture, _owner, mut visual) =
        crate::git_gutter_tests::setup(cx, GUTTER_SOURCE, GUTTER_SOURCE);
    let observed = paint(&mut visual);
    assert_eq!(observed.rows[&0].run.size.width, length(0.));
    assert!(observed.icons.is_empty());
}

#[gpui::test]
fn every_test_gutter_scene_arranges_and_becomes_ready_in_both_themes(cx: &mut TestAppContext) {
    for appearance in [Appearance::Dark, Appearance::Light] {
        for kind in [
            TestScene::GutterIcons,
            TestScene::GutterMenu,
            TestScene::GutterMenuDebug,
        ] {
            let fixture = Fixture::new(cx, true);
            fs::write(fixture.project.join(GUTTER_FILE), GUTTER_SOURCE).unwrap();
            if kind == TestScene::GutterMenuDebug {
                crate::test_scenes::prepare_test_debug_menu_fixture(&fixture.project).unwrap();
            }
            cx.update(|app| app.set_global(ThemeAdapter::new(appearance)));
            let owner = fixture.view(cx);
            let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
            for _ in 0..4 {
                visual.update(|window, cx| {
                    owner.update(cx, |view, cx| {
                        if !view.test_scene_ready(kind) {
                            view.arrange_test_scene(kind, &fixture.project, window, cx);
                        }
                    });
                });
                visual.run_until_parked();
                paint(&mut visual);
            }
            assert!(owner.read_with(&visual, |view, _| view.test_scene_ready(kind)));
            let observed = paint(&mut visual);
            match kind {
                TestScene::GutterIcons => assert_eq!(
                    observed
                        .icons
                        .values()
                        .map(|&(status, path, _)| (status, path))
                        .collect::<Vec<_>>(),
                    [
                        (Status::Unknown, "icons/play.svg"),
                        (Status::Passed, "icons/circle-check.svg"),
                        (Status::Failed, "icons/circle-x.svg"),
                        (Status::Skipped, "icons/circle.svg"),
                        (Status::Running, "icons/loader-circle.svg"),
                    ]
                ),
                TestScene::GutterMenu => owner.read_with(&visual, |view, _| {
                    let row = &view.menu.as_ref().unwrap().state.levels[0].rows[0];
                    assert_eq!(row.title(), "Run 'checkout'");
                    assert!(row.enabled);
                }),
                TestScene::GutterMenuDebug => owner.read_with(&visual, |view, _| {
                    let level = &view.menu.as_ref().unwrap().state.levels[0];
                    assert_eq!(level.rows[0].title(), "Run 'checkout'");
                    assert_eq!(level.rows[1].title(), "Debug 'checkout'");
                    assert!(level.rows[1].enabled);
                    assert_eq!(level.highlighted, Some(1));
                }),
                _ => unreachable!("only gutter scenes are arranged here"),
            }
        }
    }
}

#[gpui::test]
fn the_run_lane_is_reserved_for_python_test_files(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, true);
    let view = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    for (name, expected) in [
        ("test_example.py", true),
        ("helpers.py", false),
        ("example_test.py", true),
    ] {
        let file = fixture.project.join(name);
        fs::write(&file, "def test_example(): pass\n").unwrap();
        view.update(&mut visual, |view, cx| view.open_document(file.clone(), cx));
        visual.run_until_parked();
        assert_eq!(
            paint(&mut visual).rows[&0].run.size.width > length(0.),
            expected,
            "{name}"
        );
    }
}

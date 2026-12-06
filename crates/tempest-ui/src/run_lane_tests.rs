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

#[gpui::test]
fn rust_run_lane_skips_non_targets_and_reuses_main_rows(cx: &mut TestAppContext) {
    use crate::cargo_run_tests::{Fixture, crate_at};
    use tempest_syntax::rust_symbols::main_scans;

    let fixture = Fixture::new();
    crate_at(&fixture.root);
    let library = fixture.root.join("src/lib.rs");
    fs::write(&library, "fn helper() {}\n").unwrap();
    let mut work = fixture.open(&fixture.root, true, false, cx);
    work.open(&library);
    work.until("Cargo metadata and Rust syntax did not settle", |work| {
        work.read(|view, _| !view.cargo_run.workspaces.is_empty() && view.active_syntax_ready())
    });
    work.read(|view, cx| {
        let doc = view.documents.active().unwrap();
        let before = main_scans();
        for _ in 0..5 {
            assert_eq!(view.run_lane_width(doc, view.editor_theme(cx)), 0.);
        }
        assert_eq!(main_scans() - before, 0, "scanned a non-target");
    });

    work.open(&fixture.root.join("src/main.rs"));
    work.until("Rust target syntax did not settle", |work| {
        work.read(|view, _| view.active_syntax_ready())
    });
    work.read(|view, cx| {
        let doc = view.documents.active().unwrap();
        assert_eq!(view.cargo_main_row(doc), Some(0));
        let before = main_scans();
        for _ in 0..5 {
            assert!(view.run_lane_width(doc, view.editor_theme(cx)) > 0.);
        }
        assert_eq!(
            main_scans() - before,
            0,
            "rescanned the same document version"
        );
    });
    cx.quit();
}

#[test]
fn rust_run_lane_target_lookup_avoids_filesystem_io() {
    let source = include_str!("cargo_run.rs");
    let (_, name_lookup) = source.split_once("fn cargo_main_name").unwrap();
    let (name_lookup, _) = name_lookup.split_once("fn cargo_main_row").unwrap();
    assert!(!name_lookup.contains("is_file("));
    assert!(!name_lookup.contains("same_file("));
}

#[gpui::test]
fn rust_run_lane_falls_back_to_cargo_conventions_and_blocks_untrusted_runs(
    cx: &mut TestAppContext,
) {
    use crate::cargo_run_tests::{Fixture, crate_at};

    let fixture = Fixture::new();
    crate_at(&fixture.root);
    let mut work = fixture.open(&fixture.root, false, false, cx);
    work.update(|view, _, cx| view.answer_folder_trust(false, cx));
    for (file, source, visible) in [
        ("src/main.rs", "fn main() {}\n", true),
        ("src/bin/worker.rs", "fn main() {}\n", true),
        ("src/bin/tool/main.rs", "fn main() {}\n", true),
        ("examples/demo.rs", "fn main() {}\n", true),
        ("src/lib.rs", "fn main() {}\n", false),
        (
            "src/bin/helper.rs",
            "mod inner { fn main() {} }\nimpl App { fn main() {} }\n",
            false,
        ),
        ("examples/nested/hidden.rs", "fn main() {}\n", false),
    ] {
        let path = work.root.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, source).unwrap();
        work.open(&path);
        work.until("Rust syntax did not settle", |work| {
            work.read(|view, _| view.active_syntax_ready())
        });
        let observed = paint(&mut work.visual);
        assert_eq!(observed.icons.contains_key(&0), visible, "{file}");
        assert_eq!(
            observed.rows[&0].run.size.width > Pixels::ZERO,
            visible,
            "{file}"
        );

        if file == "src/main.rs" {
            click(&mut work.visual, observed.icons[&0].2.center());
            work.update(|view, window, cx| {
                let menu = &mut view.menu.as_mut().unwrap().state;
                assert_eq!(menu.levels[0].rows.len(), 1);
                let row = &menu.levels[0].rows[0];
                assert_eq!(row.title(), "Run 'main'");
                assert!(!row.enabled);
                assert_eq!(row.disabled_reason, Some(crate::npm_scripts::TRUST_NOTICE));
                let effect = menu.activate(0, 0);
                view.menu_effect(effect, window, cx);
                assert!(view.run_configs.temporary.is_empty());
                view.clear_menu(cx);
            });
        }
    }
    assert!(!fixture.root.join("metadata.pid").exists());
    assert!(!fixture.root.join("invocation").exists());
    cx.quit();
}

#[gpui::test]
fn rust_run_lane_uses_metadata_and_the_scene_settles_in_both_themes(cx: &mut TestAppContext) {
    use crate::{
        cargo_run_tests::{Fixture, crate_at},
        state::{
            rust_scenes::RustScene,
            scenes::{Step, find},
        },
    };
    use serde_json::json;

    let fixture = Fixture::new();
    crate_at(&fixture.root);
    let alias = fixture.root.with_file_name("linked project");
    std::os::unix::fs::symlink(&fixture.root, &alias).unwrap();
    let targets = [
        (
            "bin",
            "app",
            "src/main.rs",
            include_str!("../../../fixtures/rust-sample/src/main.rs"),
        ),
        ("bin", "worker", "src/cli.rs", "fn main() {}\n"),
        ("example", "demo", "examples/demo.rs", "fn main() {}\n"),
        ("lib", "app", "src/lib.rs", "fn main() {}\n"),
    ];
    fs::create_dir(fixture.root.join("examples")).unwrap();
    for (_, _, file, source) in targets {
        fs::write(fixture.root.join(file), source).unwrap();
    }
    fs::write(fixture.root.join("examples/unlisted.rs"), "fn main() {}\n").unwrap();
    let metadata = json!({
        "workspace_root": alias,
        "packages": [{
            "name": "app",
            "manifest_path": alias.join("Cargo.toml"),
            "targets": targets.map(|(kind, name, file, _)| json!({
                "name": name, "kind": [kind], "src_path": alias.join(file),
            })),
        }],
    });
    fs::write(fixture.root.join("metadata.json"), metadata.to_string()).unwrap();

    let scene = RustScene::RunGutter;
    let registered = find("rust-run-gutter").unwrap();
    assert!(registered.tree_required);
    assert_eq!(
        registered.steps,
        &[Step::ShowShell, Step::MainTree, Step::Rust(scene)]
    );
    for appearance in [Appearance::Dark, Appearance::Light] {
        let mut work = fixture.open(&alias, true, false, cx);
        work.update(|_, window, cx| {
            window.activate_window();
            window.resize(gpui::size(length(1440.), length(900.)));
            cx.set_global(ThemeAdapter::new(appearance));
        });
        crate::rust_scenes_tests::arrange_until_ready(&mut work, scene);
        let observed = paint(&mut work.visual);
        let (status, icon, bounds) = observed.icons[&2];
        assert_eq!((status, icon), (Status::Unknown, "icons/play.svg"));
        assert_eq!(observed.icons.len(), 4);
        assert_eq!(observed.icons[&16].0, Status::Passed);
        assert_eq!(observed.icons[&16].1, "icons/circle-check.svg");
        assert_eq!(observed.icons[&21].0, Status::Failed);
        assert_eq!(observed.icons[&21].1, "icons/circle-x.svg");
        assert_eq!(observed.icons[&12].0, Status::Failed, "module status");
        work.read(|view, _| {
            assert!(view.scene_caret_held());
            assert!(view.language_server_process_id().is_none());
            let menu = view
                .menu
                .as_ref()
                .expect("the scene opens the Cargo run menu");
            assert!(!menu.animate);
            let rows = &menu.state.levels[0].rows;
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].title(), "Run 'app'");
            assert!(rows[0].enabled);
        });
        assert!(work.bounds("menu-row-0-0").is_some());
        if appearance == Appearance::Light {
            continue;
        }
        work.update(|view, _, cx| view.clear_menu(cx));
        paint(&mut work.visual);
        click(&mut work.visual, bounds.center());
        work.update(|view, window, cx| {
            let menu = &mut view.menu.as_mut().unwrap().state;
            assert_eq!(menu.levels[0].rows.len(), 1);
            let row = &menu.levels[0].rows[0];
            assert!(row.enabled);
            assert_eq!(row.title(), "Run 'app'");
            let effect = menu.activate(0, 0);
            view.menu_effect(effect, window, cx);
        });
        work.until("Cargo binary did not run", |_| {
            fs::read_to_string(fixture.root.join("invocation")).is_ok_and(|contents| {
                contents == format!("{}\nrun\n-p\napp\n--bin\napp\n", fixture.root.display())
            })
        });
        for (file, expected) in [
            ("src/cli.rs", Some("Run 'worker'")),
            ("examples/demo.rs", Some("Run 'demo'")),
            ("examples/unlisted.rs", None),
            ("src/lib.rs", None),
        ] {
            work.open(&work.root.join(file));
            work.until("Rust syntax did not settle", |work| {
                work.read(|view, _| view.active_syntax_ready())
            });
            let observed = paint(&mut work.visual);
            if let Some(title) = expected {
                click(&mut work.visual, observed.icons[&0].2.center());
                work.read(|view, _| {
                    let row = &view.menu.as_ref().unwrap().state.levels[0].rows[0];
                    assert!(row.enabled);
                    assert_eq!(row.title(), title);
                });
                work.update(|view, _, cx| view.clear_menu(cx));
            } else {
                assert!(observed.icons.is_empty(), "{file}");
                assert_eq!(observed.rows[&0].run.size.width, Pixels::ZERO, "{file}");
            }
        }
    }
    cx.quit();
}

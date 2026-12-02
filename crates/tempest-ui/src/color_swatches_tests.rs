use crate::{
    refactor_test_support::Workbench,
    state::{syntax::DocumentSyntax, theme::Appearance, web_scenes::WebScene},
    theme_adapter::{ThemeAdapter, color},
};
use gpui::TestAppContext;
use std::{ops::Range, path::Path};
use tempest_syntax::language_for_path;
use tempest_text::{Buffer, Change, SelectionSet, Transaction};

#[test]
fn swatch_ranges_follow_edits_and_only_current_windows_publish() {
    let mut buffer = Buffer::new(".card { color: #369; }\n.next { color: red; }");
    let language = language_for_path("palette.css").unwrap();
    let mut syntax = DocumentSyntax::default();
    let mut version = 0;
    let first = 0..buffer.line_to_byte(1);
    let initial = syntax
        .request(language, buffer.snapshot(), version, vec![first.clone()])
        .unwrap();
    assert!(syntax.finish(initial.run(), version));
    let scan = syntax.request_swatches(&buffer, version).unwrap();
    assert!(syntax.swatches.finish(scan.run(), version));
    assert!(syntax.swatches_settled(version));
    let anchors = |syntax: &DocumentSyntax| {
        syntax
            .swatches
            .snapshot
            .on_row(0..=usize::MAX)
            .iter()
            .map(|s| s.range.clone())
            .collect::<Vec<Range<usize>>>()
    };
    assert_eq!(anchors(&syntax), [15..19]);

    let scrolling = syntax
        .request(
            language,
            buffer.snapshot(),
            version,
            vec![0..buffer.len_bytes()],
        )
        .unwrap();
    // The scan can use the current tree even while the new highlights are pending.
    let stale_scan = syntax.request_swatches(&buffer, version).unwrap();
    assert!(!syntax.swatches_settled(version));

    let mut selections = SelectionSet::caret(0);
    let mut apply = |range, text, syntax: &mut DocumentSyntax, buffer: &mut Buffer| {
        let record = Transaction::new(
            vec![Change::new(range, text)],
            selections.clone(),
            selections.clone(),
        )
        .apply(buffer, &mut selections)
        .unwrap();
        syntax.edited(&[record]);
    };
    apply(0..0, "/*色*/ ", &mut syntax, &mut buffer);
    version += 1;
    assert_eq!(anchors(&syntax), [23..27]);
    let end = buffer.len_bytes();
    apply(end..end, "\n", &mut syntax, &mut buffer);
    version += 1;
    assert_eq!(anchors(&syntax), [23..27]);
    assert!(!syntax.swatches.finish(stale_scan.run(), version));
    assert!(
        syntax.finish(scrolling.run(), version),
        "returns the parser"
    );
    assert_eq!(
        anchors(&syntax),
        [23..27],
        "stale result cannot replace shifted swatches"
    );
    let second = buffer.line_to_byte(1)..buffer.len_bytes();
    let current = syntax
        .request(language, buffer.snapshot(), version, vec![second])
        .unwrap();
    assert!(syntax.finish(current.run(), version));
    let scan = syntax.request_swatches(&buffer, version).unwrap();
    assert!(syntax.swatches.finish(scan.run(), version));
    assert!(syntax.swatches_settled(version));
    assert_eq!(
        anchors(&syntax),
        [46..49],
        "publishes the new viewport only"
    );
    apply(47..48, "x", &mut syntax, &mut buffer);
    assert!(
        anchors(&syntax).is_empty(),
        "editing a literal drops its stale swatch"
    );
}

#[gpui::test]
fn swatch_scenes_paint_real_squares_with_inlay_hints_off_and_power_save_on(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/web-sample");
    for appearance in [Appearance::Dark, Appearance::Light] {
        let mut work = Workbench::new(&root, cx);
        work.visual
            .update(|_, app| app.set_global(ThemeAdapter::new(appearance)));
        work.update(|view, _, cx| {
            view.prepare_web_scene_driver();
            view.disable_inlay_hints_for_driver();
            view.settings.inlay_enabled = false;
            view.set_power_save(true, cx);
        });
        for (scene, squares, translucent) in [
            (WebScene::ColorSwatchesCss, 10, 5),
            (WebScene::ColorSwatchesTs, 3, 1),
        ] {
            assert!(!work.read(|view, _| view.web_scene_ready(scene)));
            work.update(|view, window, cx| view.arrange_web_scene(scene, window, cx));
            work.until(scene.file(), |work| {
                work.read(|view, _| view.web_scene_ready(scene))
            });
            work.visual.update(|window, app| {
                window.refresh();
                window.draw(app).clear(app);
                let a = app.global::<ThemeAdapter>();
                let colors = &a.theme.color;
                let light = color(colors.editor_swatch_checker_light).into();
                let dark = color(colors.editor_swatch_checker_dark).into();
                let quads = window.painted_quads();
                assert_eq!(
                    crate::color_swatches::painted_bounds(window, a).len(),
                    squares,
                    "{appearance:?} {scene:?}"
                );
                assert_eq!(
                    quads.iter().filter(|q| q.background == light).count(),
                    translucent,
                    "checker base"
                );
                assert_eq!(
                    quads.iter().filter(|q| q.background == dark).count(),
                    2 * translucent,
                    "checker cells"
                );
            });
        }
    }
}

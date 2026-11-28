use gpui::{Bounds, Pixels, TestAppContext, size};
use serde_json::json;

use crate::{
    breadcrumbs::Placement,
    outline_tests::{Harness, symbol},
    state::{
        dock::ToolWindowId,
        file_policy::FileMode,
        git_view::{DiffBase, DiffTab, GitView},
        merge::MergeTab,
        navigation::Direction,
        settings::Settings,
    },
    theme_adapter::{ThemeAdapter, length},
};

fn draw(h: &mut Harness) {
    h.visual.run_until_parked();
    h.visual.update(|window, app| {
        window.refresh();
        window.draw(app).clear(app);
    });
}

fn bounds(h: &mut Harness, selector: &'static str) -> Bounds<Pixels> {
    h.visual
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing {selector}"))
}

fn set(h: &mut Harness, change: impl FnOnce(&mut Settings)) {
    h.owner.update(&mut h.visual, |view, cx| {
        let mut settings = view.settings.clone();
        change(&mut settings);
        view.apply_settings(Ok(settings), cx);
    });
    draw(h);
}

fn select(h: &mut Harness, byte: usize) {
    h.owner.update(&mut h.visual, |view, cx| {
        view.select_at(byte, false, false, cx)
    });
    draw(h);
}

fn source_byte(h: &Harness, needle: &str) -> usize {
    h.owner.read_with(&h.visual, |view, _| {
        view.documents
            .active()
            .unwrap()
            .buffer
            .as_ref()
            .unwrap()
            .to_string()
            .find(needle)
            .unwrap()
    })
}

fn has_crumb(h: &mut Harness, selector: &'static str) -> bool {
    h.visual.debug_bounds(selector).is_some()
}

#[gpui::test]
fn the_default_strip_is_below_the_editor(cx: &mut TestAppContext) {
    let mut h = Harness::with_default_settings(cx);
    draw(&mut h);
    assert_eq!(
        bounds(&mut h, "editor-region").bottom(),
        bounds(&mut h, "breadcrumbs-bottom").top()
    );
    h.close();
}

#[gpui::test]
fn top_placement_paints_the_strip_above_the_editor(cx: &mut TestAppContext) {
    let mut h = Harness::with_default_settings(cx);
    set(&mut h, |settings| {
        settings.breadcrumbs_placement = Placement::Top
    });
    assert_eq!(
        bounds(&mut h, "breadcrumbs-top").bottom(),
        bounds(&mut h, "editor-region").top()
    );
    assert!(h.visual.debug_bounds("breadcrumbs-bottom").is_none());
    h.close();
}

#[gpui::test]
fn disabling_breadcrumbs_removes_the_strip(cx: &mut TestAppContext) {
    let mut h = Harness::with_default_settings(cx);
    draw(&mut h);
    bounds(&mut h, "breadcrumbs-bottom");
    set(&mut h, |settings| settings.breadcrumbs_enabled = false);
    assert!(h.visual.debug_bounds("breadcrumbs-bottom").is_none());
    h.close();
}

#[gpui::test]
fn the_strip_is_absent_from_git_diff_and_merge_tabs(cx: &mut TestAppContext) {
    let mut h = Harness::with_default_settings(cx);
    draw(&mut h);
    bounds(&mut h, "breadcrumbs-bottom");
    h.owner.update(&mut h.visual, |view, cx| {
        let path = view.documents.active().unwrap().path.clone();
        let diff = GitView::Diff(DiffTab::new(path.clone(), DiffBase::HeadVsWorktree));
        view.documents.open_view(path, diff);
        cx.notify();
    });
    draw(&mut h);
    assert!(h.visual.debug_bounds("breadcrumbs-bottom").is_none());
    let id = h.open("b.ts");
    draw(&mut h);
    bounds(&mut h, "breadcrumbs-bottom");
    h.owner.update(&mut h.visual, |view, cx| {
        let doc = view.documents.get_mut(id).unwrap();
        let entry = tempest_git::Entry::Conflicted {
            path: doc.path.clone(),
            kind: tempest_git::ConflictKind::BothModified,
            stages: [None, None, None],
        };
        let (buffer, merge) =
            MergeTab::from_sides(entry, b"let x = 1;".to_vec(), b"let x = 2;".to_vec());
        doc.replace_merge_buffer(buffer).unwrap();
        doc.view = Some(GitView::Merge(merge));
        cx.notify();
    });
    draw(&mut h);
    assert!(h.visual.debug_bounds("breadcrumbs-bottom").is_none());
    h.close();
}

#[gpui::test]
fn files_without_language_features_have_no_strip(cx: &mut TestAppContext) {
    let mut h = Harness::with_default_settings(cx);
    let id = h.document();
    h.owner.update(&mut h.visual, |view, cx| {
        view.documents.get_mut(id).unwrap().mode = FileMode::Large {
            size_bytes: 50_000_000,
        };
        cx.notify();
    });
    draw(&mut h);
    assert!(h.visual.debug_bounds("breadcrumbs-bottom").is_none());
    h.open("plain.txt");
    draw(&mut h);
    assert!(h.visual.debug_bounds("breadcrumbs-bottom").is_none());
    h.close();
}

#[gpui::test]
fn the_class_and_method_appear_in_order_with_kind_glyphs(cx: &mut TestAppContext) {
    let mut h = Harness::with_default_settings(cx);
    h.ready();
    let method = source_byte(&h, "run");
    select(&mut h, method);
    assert!(bounds(&mut h, "breadcrumb-Outer").right() < bounds(&mut h, "breadcrumb-run").left());
    bounds(&mut h, "breadcrumb-glyph-0-icons/symbol-class.svg");
    bounds(&mut h, "breadcrumb-glyph-1-icons/symbol-method.svg");
    h.close();
}

#[gpui::test]
fn a_caret_outside_symbols_keeps_an_empty_strip_at_full_height(cx: &mut TestAppContext) {
    let mut h = Harness::with_default_settings(cx);
    h.ready();
    let method = source_byte(&h, "run");
    select(&mut h, method);
    let full = bounds(&mut h, "breadcrumbs-bottom");
    assert!(has_crumb(&mut h, "breadcrumb-run"));
    let end = h.owner.read_with(&h.visual, |view, _| {
        view.documents
            .active()
            .unwrap()
            .buffer
            .as_ref()
            .unwrap()
            .len_bytes()
    });
    select(&mut h, end);
    assert!(!has_crumb(&mut h, "breadcrumb-run"));
    assert!(!has_crumb(&mut h, "breadcrumb-leaf"));
    assert_eq!(
        bounds(&mut h, "breadcrumbs-bottom").size.height,
        full.size.height
    );
    h.close();
}

#[gpui::test]
fn the_strip_reserves_its_height_before_symbols_arrive(cx: &mut TestAppContext) {
    let mut h = Harness::with_default_settings(cx);
    set(&mut h, |settings| settings.breadcrumbs_enabled = false);
    h.write(".mode", b"hold");
    let document = h.open("b.ts");
    set(&mut h, |settings| settings.breadcrumbs_enabled = true);
    h.until(|view| view.outline.request_pending(document));
    draw(&mut h);
    let height = h.owner.read_with(&h.visual, |_, app| {
        length(
            app.global::<ThemeAdapter>()
                .scales
                .metric
                .breadcrumbs_height,
        )
    });
    assert_eq!(bounds(&mut h, "breadcrumbs-bottom").size.height, height);
    assert!(!has_crumb(&mut h, "breadcrumb-Second"));
    h.owner.read_with(&h.visual, |view, _| {
        assert!(view.active_outline().1.is_none())
    });
    h.close();
}

#[gpui::test]
fn the_strip_changes_only_the_editor_regions_height(cx: &mut TestAppContext) {
    let mut h = Harness::with_default_settings(cx);
    draw(&mut h);
    let geometry = |h: &mut Harness| {
        let editor = bounds(h, "editor-region");
        let inset = h.visual.update(|window, app| {
            let view = h.owner.read(app);
            let (_, area) = view.input.bounds.unwrap();
            view.input_range_bounds(0..0, area, window, app)
                .unwrap()
                .origin
                .x
                - area.origin.x
        });
        (editor, inset)
    };
    let (with, gutter_with) = geometry(&mut h);
    let expected = h.owner.read_with(&h.visual, |_, app| {
        length(
            app.global::<ThemeAdapter>()
                .scales
                .metric
                .breadcrumbs_height,
        )
    });
    set(&mut h, |settings| settings.breadcrumbs_enabled = false);
    let (without, gutter_without) = geometry(&mut h);
    assert_eq!(with.origin.x, without.origin.x);
    assert_eq!(with.size.width, without.size.width);
    assert_eq!(gutter_with, gutter_without);
    assert_eq!(without.size.height - with.size.height, expected);
    h.close();
}

#[gpui::test]
fn moving_inside_a_symbol_reuses_the_path_and_crossing_rebuilds_it_once(cx: &mut TestAppContext) {
    let mut h = Harness::with_default_settings(cx);
    h.ready();
    let method = source_byte(&h, "run");
    select(&mut h, method);
    let lookups = |h: &Harness| {
        h.owner
            .read_with(&h.visual, |view, _| view.breadcrumb_path_builds())
    };
    let before = lookups(&h);
    select(&mut h, method + 1);
    assert_eq!(lookups(&h), before);
    let leaf = source_byte(&h, "leaf");
    select(&mut h, leaf);
    assert_eq!(lookups(&h), before + 1);
    assert!(has_crumb(&mut h, "breadcrumb-leaf"));
    h.close();
}

#[gpui::test]
fn a_long_path_collapses_outer_crumbs_and_keeps_the_innermost_whole(cx: &mut TestAppContext) {
    let mut h = Harness::with_default_settings(cx);
    let name = "VeryLongOuterClassName".repeat(12);
    h.answer(
        ".b.answer",
        json!([symbol(
            &name,
            5,
            0,
            2,
            vec![symbol(
                &format!("{name}Inner"),
                5,
                0,
                2,
                vec![symbol("run", 6, 1, 1, vec![])]
            )],
        )]),
    );
    h.open("b.ts");
    h.ready();
    let method = source_byte(&h, "run");
    select(&mut h, method);
    let full_width = bounds(&mut h, "breadcrumb-run").size.width;
    h.visual.simulate_resize(size(length(510.), length(650.)));
    draw(&mut h);
    bounds(&mut h, "breadcrumb-ellipsis");
    assert!(!has_crumb(
        &mut h,
        "breadcrumb-glyph-0-icons/symbol-class.svg"
    ));
    assert_eq!(bounds(&mut h, "breadcrumb-run").size.width, full_width);
    h.close();
}

#[gpui::test]
fn a_crumb_click_navigates_to_its_selection_and_adds_one_back_entry(cx: &mut TestAppContext) {
    let mut h = Harness::with_default_settings(cx);
    h.ready();
    let method = source_byte(&h, "run");
    select(&mut h, method);
    let class = h.owner.read_with(&h.visual, |view, _| {
        view.active_outline().1.unwrap().data.nodes[0]
            .selection
            .start
    });
    let target = bounds(&mut h, "breadcrumb-Outer").center();
    h.visual.simulate_click(target, Default::default());
    draw(&mut h);
    h.owner.update(&mut h.visual, |view, _| {
        assert_eq!(
            view.documents.active().unwrap().selections.selections[0].head,
            class
        );
        assert_eq!(view.history.target(Direction::Back).unwrap().byte, method);
        view.history.moved(Direction::Back, None);
        assert!(view.history.target(Direction::Back).is_none());
    });
    h.close();
}

#[gpui::test]
fn breadcrumbs_alone_request_the_outline(cx: &mut TestAppContext) {
    let mut h = Harness::with_default_settings(cx);
    h.ready();
    h.owner.read_with(&h.visual, |view, _| {
        assert!(!view.dock.showing(ToolWindowId::Structure))
    });
    assert!(
        h.fixture
            .messages()
            .iter()
            .any(|msg| msg["method"] == "textDocument/documentSymbol")
    );
    h.close();
}

#[gpui::test]
fn typing_past_the_snapshot_method_end_keeps_its_crumb(cx: &mut TestAppContext) {
    let mut h = Harness::with_default_settings(cx);
    h.ready();
    let end = h.owner.read_with(&h.visual, |view, _| {
        view.active_outline().1.unwrap().data.nodes[1].range.end
    });
    select(&mut h, end - 1);
    h.edit("abc");
    draw(&mut h);
    h.owner.read_with(&h.visual, |view, _| {
        let doc = view.documents.active().unwrap();
        let outline = view.active_outline().1.unwrap();
        assert!(outline.version < doc.version);
        assert!(doc.selections.selections[0].head > end);
    });
    assert!(has_crumb(&mut h, "breadcrumb-Outer"));
    assert!(has_crumb(&mut h, "breadcrumb-run"));
    h.close();
}

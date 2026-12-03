use super::{chevron_strip, shape};
use crate::{
    git_gutter_tests::{click, marker_center},
    input::tests::setup_document,
    state::git_markers::{ChangeKind, Marker},
    test_scenes::{GUTTER_FILE, GUTTER_SOURCE},
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{TestAppContext, VisualTestContext, point, size};
use std::ops::Range;
use tempest_test::{RunnerKind, list_tests_for};
use tempest_text::SelectionSet;

#[gpui::test]
fn lens_rows_do_not_activate_any_gutter_lane(cx: &mut TestAppContext) {
    let source = format!("// {}\n{GUTTER_SOURCE}", "preceding ".repeat(28));
    let (temp, owner, mut visual) = setup_document(cx, GUTTER_FILE, source.as_bytes());
    visual.simulate_resize(size(length(720.), length(460.)));
    let draw = |visual: &mut VisualTestContext| {
        visual.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
    };
    owner.update(&mut visual, |view, cx| {
        let id = view.documents.active.unwrap();
        view.bookmarks = Some(
            tempest_bookmarks::BookmarkStore::open(&temp.path().join("support"), temp.path())
                .unwrap(),
        );
        view.canonical_file_operation_root = Some(temp.path().canonicalize().unwrap());
        view.update_line_bookmark(id, 1, None, cx);
        let doc = view.documents.get_mut(id).unwrap();
        let store = view.bookmarks.as_mut().unwrap();
        let bookmark = store.in_file(&doc.path)[0].id;
        store.set_description(bookmark, "Review this test").unwrap();
        view.git.marker_root = doc.path.parent().map(|root| root.to_path_buf());
        doc.changes.publish(
            doc.changes.generation,
            vec![Marker {
                rows: 1..2,
                kind: ChangeKind::Modified,
                staged: false,
            }],
        );
        let path = doc.key().unwrap().path();
        view.tests.state.expect_listing(path, doc.version);
        assert!(view.tests.state.set_listed(
            path,
            doc.version,
            list_tests_for(RunnerKind::Vitest, path, &source)
        ));
        view.select_at(source.find("describe").unwrap(), false, false, cx);
    });
    draw(&mut visual);
    visual.simulate_keystrokes("alt-cmd-[");
    owner.update(&mut visual, |view, cx| view.select_at(0, false, false, cx));

    for wrapped in [false, true] {
        owner.update(&mut visual, |view, cx| {
            let group = view.documents.groups.focused();
            let doc = view
                .documents
                .get_mut(view.documents.active.unwrap())
                .unwrap();
            assert!(doc.folds.header(1).is_some());
            doc.views.extras.wrap.override_on = Some(wrapped);
            doc.set_view_lens_lines(group, vec![1]);
            cx.notify();
        });
        let marker = marker_center(&mut visual, 1);
        let run = crate::run_lane_tests::paint(&mut visual).icons[&1]
            .2
            .center();
        let (bounds, row_height, fold_top, number, chevron, bookmark) =
            visual.update(|window, cx| {
                let view = owner.read(cx);
                let doc = view.documents.active().unwrap();
                let a = cx.global::<ThemeAdapter>();
                let cell = shape("0".into(), color(a.theme.color.text_primary), a, window)
                    .width()
                    .into();
                let lanes = view.gutter_lanes(
                    Some(doc),
                    doc.buffer.as_ref().unwrap().line_count(),
                    cell,
                    a,
                );
                let bounds = view.input.bounds.unwrap().1;
                let x = |lane: Range<f32>| {
                    assert!(!lane.is_empty());
                    bounds.left() + length((lane.start + lane.end) / 2.)
                };
                let height = a.scales.typography.code_md.line;
                let v = doc.viewport.borrow();
                assert_eq!(v.wrap.is_some(), wrapped);
                let fold_top = bounds.top()
                    + length(
                        a.scales.space.step_1
                            + (doc.folds.map().to_display(1) as f32 + 0.5) * height
                            - v.y,
                    );
                let chevron = chevron_strip(
                    bounds.left() + length(lanes.fold.end),
                    marker.y - length(height / 2.),
                    a,
                )
                .center()
                .x;
                let pane = doc.views.live;
                let bookmark = view
                    .tooltips
                    .bounds_for(&format!("bookmark-{pane:?}-1"))
                    .unwrap();
                assert_eq!(length(bookmark.y + bookmark.height / 2.), marker.y);
                (
                    bounds,
                    length(height),
                    fold_top,
                    x(lanes.numbers),
                    chevron,
                    x(lanes.bookmark),
                )
            });
        assert_eq!(marker.y, run.y);
        assert_eq!(marker.y > fold_top, wrapped);
        let lens = |x| point(x, marker.y - row_height);
        for x in [number, run.x, marker.x, chevron, bookmark] {
            click(&mut visual, lens(x));
            owner.read_with(&visual, |view, _| {
                let doc = view.documents.active().unwrap();
                assert_eq!(doc.selections, SelectionSet::caret(0));
                assert!(doc.folds.header(1).is_some());
                assert!(doc.breakpoints.rows().is_empty());
                assert!(view.tests.menu_target.is_none() && view.menu.is_none());
                assert!(view.git.marker_press.is_none() && view.hunk_popup.is_none());
                let marks = view.bookmarks.as_ref().unwrap().in_file(&doc.path);
                assert_eq!(marks.len(), 1);
                assert_eq!(marks[0].target, tempest_bookmarks::Target::Line(1));
            });
        }

        // These handlers receive fold coordinates after the wrapped hit is
        // translated. Check their guards independently of the paint-time guard.
        visual.update(|window, app| {
            owner.update(app, |view, cx| {
                let gap = |x| point(x, fold_top - row_height);
                view.breakpoint_press_at(gap(number), bounds, false, window, cx);
                view.run_press_at(gap(run.x), bounds, window, cx);
                view.change_press_at(gap(marker.x), bounds, window, cx);
                view.fold_press_at(lens(chevron), bounds, window, cx);
                let doc = view.documents.active().unwrap();
                assert!(doc.breakpoints.rows().is_empty() && doc.folds.header(1).is_some());
                assert!(view.tests.menu_target.is_none() && view.git.marker_press.is_none());

                view.change_press_at(point(marker.x, fold_top), bounds, window, cx);
                assert_eq!(view.git.marker_press.take().unwrap().row, 1);
            })
        });
        click(&mut visual, run);
        owner.update(&mut visual, |view, cx| {
            assert_eq!(
                view.menu.as_ref().unwrap().state.levels[0].rows[0].title(),
                "Run 'checkout'",
            );
            view.clear_menu(cx);
        });
        draw(&mut visual);
        click(&mut visual, point(number, marker.y));
        owner.update(&mut visual, |view, cx| {
            assert!(view.documents.active().unwrap().breakpoints.at(1).is_some());
            view.toggle_breakpoint_at(1, cx);
        });
    }
}

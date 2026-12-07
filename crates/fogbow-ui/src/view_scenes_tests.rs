use crate::{
    foundation::Foundation, git_gutter_tests::click, input::tests::setup, state::scenes::ViewScene,
    view_scenes::fixture,
};
use gpui::{Entity, TestAppContext, VisualTestContext};
use std::path::Path;

fn arrange_region_scene(
    cx: &mut TestAppContext,
    kind: ViewScene,
) -> (tempfile::TempDir, Entity<Foundation>, VisualTestContext) {
    let (temp, owner, mut visual) = setup(cx, b"");
    let root = temp.path().canonicalize().unwrap();
    let relative = fixture(kind);
    let path = root.join(relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/ts-sample")
            .join(relative),
        &path,
    )
    .unwrap();

    let arrange = |visual: &mut VisualTestContext| {
        visual.update(|window, app| {
            owner.update(app, |view, cx| {
                if !view.view_scene_ready(kind) {
                    view.arrange_view_scene(kind, &root, window, cx);
                }
                view.view_scene_ready(kind)
            })
        })
    };
    assert!(!arrange(&mut visual), "the fixture has not loaded yet");
    for _ in 0..12 {
        visual.run_until_parked();
        visual.update(|window, app| {
            window.refresh();
            window.draw(app).clear(app);
        });
        if arrange(&mut visual) {
            owner.read_with(&visual, |view, _| {
                assert_eq!(view.documents.active().unwrap().path, path);
                assert!(view.lsp_status.server.is_none());
            });
            return (temp, owner, visual);
        }
    }
    panic!("{kind:?} did not reach readiness");
}

#[gpui::test]
fn regions_folded_reaches_readiness_and_hides_the_end_marker(cx: &mut TestAppContext) {
    let kind = ViewScene::RegionsFolded;
    let (temp, owner, mut visual) = arrange_region_scene(cx, kind);
    let root = temp.path().canonicalize().unwrap();
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            view.arrange_view_scene(kind, &root, window, cx);
        });
    });
    visual.run_until_parked();
    owner.read_with(&visual, |view, _| {
        assert!(view.view_scene_ready(kind));
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.folds.len(), 1);
        let source = doc.buffer.as_ref().unwrap().to_string();
        let body = source.find("turnHalf").unwrap();
        let end = source.rfind("//#endregion").unwrap();
        let tail = source.find("quarterTurn").unwrap();
        // Prepaint requests syntax for the text runs it laid out.
        let ranges = doc.syntax.desired();
        let laid_out = |byte| ranges.iter().any(|range| range.contains(&byte));
        assert!(laid_out(0));
        assert!(!laid_out(body));
        assert!(!laid_out(end));
        assert!(laid_out(tail));
    });
}

#[gpui::test]
fn regions_unfolded_reaches_readiness_with_the_outer_chevron_hovered(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = arrange_region_scene(cx, ViewScene::RegionsUnfolded);
    let position = visual.update(|window, _| window.mouse_position());
    // At readiness the same pointer position can click the outer chevron.
    click(&mut visual, position);
    owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        assert!(doc.folds.header(0).is_some());
        assert!(!view.view_scene_ready(ViewScene::RegionsUnfolded));
    });
}

#[gpui::test]
fn indent_guides_scene_highlights_the_nested_block_through_a_blank_line(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = arrange_region_scene(cx, ViewScene::IndentGuides);
    let line = owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        let buffer = doc.buffer.as_ref().unwrap();
        let line = buffer.byte_to_line(doc.selections.selections[0].head);
        assert_eq!(buffer.line(line + 1).unwrap().to_string(), "\n");
        line
    });
    let painted = crate::indent_guides_tests::painted_guides(&mut visual);
    assert!(painted.contains(&(line, 4, true)));
    assert!(painted.contains(&(line + 1, 4, true)));
    assert!(painted.contains(&(line, 3, false)));
    assert!(!painted.contains(&(line - 2, 4, true)));
}

#[gpui::test]
fn split_scenes_reach_readiness_with_different_carets(cx: &mut TestAppContext) {
    for kind in [ViewScene::SplitRight, ViewScene::SplitDown] {
        let (temp, owner, mut visual) = arrange_region_scene(cx, kind);
        let root = temp.path().canonicalize().unwrap();
        visual.update(|window, app| {
            owner.update(app, |view, cx| {
                view.arrange_view_scene(kind, &root, window, cx)
            });
        });
        let [first, second] = owner.read_with(&visual, |view, _| {
            let groups = &view.documents.groups;
            let [first, second] = groups.order().try_into().unwrap();
            let doc = view.documents.active().unwrap();
            assert_eq!(groups.group(first).unwrap().active, Some(doc.id));
            assert_eq!(groups.group(second).unwrap().active, Some(doc.id));
            assert_eq!(groups.focused(), second);
            let first_view = doc.view_of(first);
            let second_view = doc.view_of(second);
            let first_selection = first_view.selections.selections[0];
            let second_selection = second_view.selections.selections[0];
            assert!(!first_selection.is_empty());
            assert!(second_selection.is_empty());
            assert_ne!(first_selection.head, second_selection.head);
            assert!(first_view.viewport.borrow().y < second_view.viewport.borrow().y);
            assert!(view.document_scene_ready);
            [first, second]
        });
        let first = visual
            .debug_bounds(format!("editor-group-{first}").leak())
            .unwrap();
        let second = visual
            .debug_bounds(format!("editor-group-{second}").leak())
            .unwrap();
        match kind {
            ViewScene::SplitRight => assert!(first.right() < second.left()),
            ViewScene::SplitDown => assert!(first.bottom() < second.top()),
            _ => unreachable!(),
        }
    }
}

#[gpui::test]
fn column_scenes_reach_readiness(cx: &mut TestAppContext) {
    for kind in [ViewScene::ColumnBlock, ViewScene::ColumnBlockTelex] {
        let (temp, owner, mut visual) = arrange_region_scene(cx, kind);
        let root = temp.path().canonicalize().unwrap();
        visual.update(|window, app| {
            owner.update(app, |view, cx| {
                view.arrange_view_scene(kind, &root, window, cx)
            });
        });
        visual.run_until_parked();
        assert!(visual.debug_bounds("status-column").is_some());
        owner.read_with(&visual, |view, _| {
            assert!(view.view_scene_ready(kind));
            let doc = view.documents.active().unwrap();
            assert_eq!(doc.selections.selections.len(), 5);
            assert_eq!(
                view.composition()
                    .map(|composition| composition.text.as_str()),
                (kind == ViewScene::ColumnBlockTelex).then_some("tiế")
            );
            if kind == ViewScene::ColumnBlockTelex {
                let (painted, _, _) = view.editor_snapshot().unwrap();
                assert_eq!(painted.serialize().matches("tiế").count(), 5);
                assert!(!doc.buffer.as_ref().unwrap().serialize().contains("tiế"));
            }
        });
    }
}

#[gpui::test]
fn soft_wrap_scenes_reach_readiness(cx: &mut TestAppContext) {
    for kind in [ViewScene::SoftWrap, ViewScene::SoftWrapMarkdown] {
        let (_temp, owner, visual) = arrange_region_scene(cx, kind);
        owner.read_with(&visual, |view, _| {
            assert!(view.view_scene_ready(kind), "{kind:?}");
            let doc = view.documents.active().unwrap();
            let typescript = kind == ViewScene::SoftWrap;
            assert_eq!(doc.folds.len(), usize::from(typescript));
            assert_eq!(
                doc.views.extras.wrap.override_on,
                typescript.then_some(true)
            );
            assert!(!view.settings.soft_wrap);
            let wrap = doc.viewport.borrow();
            let wrap = wrap.wrap.as_ref().unwrap();
            let buffer = doc.buffer.as_ref().unwrap();
            if typescript {
                assert_eq!(wrap.row_at(buffer, 1).line, 0);
                assert!(!wrap.row_at(buffer, 1).first);
            } else {
                let row = wrap.first_display(2);
                assert!(!wrap.row_at(buffer, row + 1).first);
            }
        });
    }
}

#[gpui::test]
fn markdown_wraps_by_default_and_typescript_does_not(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = arrange_region_scene(cx, ViewScene::SoftWrapMarkdown);
    let root = temp.path().canonicalize().unwrap();
    let relative = fixture(ViewScene::SoftWrap);
    let path = root.join(relative);
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/ts-sample")
            .join(relative),
        &path,
    )
    .unwrap();
    owner.update(&mut visual, |view, cx| view.open_document(path.clone(), cx));
    visual.run_until_parked();
    visual.update(|window, app| {
        window.refresh();
        window.draw(app).clear(app);
    });
    owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.path, path);
        let viewport = doc.viewport.borrow();
        assert!(viewport.content_width > viewport.width);
        assert!(viewport.wrap.is_none());
        assert!(doc.views.extras.wrap.override_on.is_none());
    });
}

#[gpui::test]
fn sticky_lines_scene_reaches_readiness_with_three_pinned_headers(cx: &mut TestAppContext) {
    let kind = ViewScene::StickyLines;
    let (temp, owner, mut visual) = arrange_region_scene(cx, kind);
    let root = temp.path().canonicalize().unwrap();
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            view.arrange_view_scene(kind, &root, window, cx)
        })
    });
    visual.run_until_parked();
    owner.read_with(&visual, |view, cx| {
        assert!(view.view_scene_ready(kind));
        let doc = view.documents.active().unwrap();
        let line = cx
            .global::<crate::theme_adapter::ThemeAdapter>()
            .scales
            .typography
            .code_md
            .line;
        let viewport = doc.viewport.borrow();
        assert_eq!(viewport.y, 32. * line);
        assert_eq!(viewport.top_inset, 3. * line);
    });
}

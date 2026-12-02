use gpui::{Bounds, EntityInputHandler, TestAppContext, point, size};
use tempest_text::Selection;

use crate::{
    owned_popup::Owned,
    refactor_test_support::Workbench,
    state::actions::ActionId,
    theme_adapter::{ThemeAdapter, color, length},
};

const OPEN: &str = "alt-cmd-t";

#[gpui::test]
fn shortcut_opens_surround_and_digit_three_wraps_with_one_undo(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    let source = "read(value);\n";
    let file = work.write("sample.ts", source);
    let id = work.open(&file);
    work.keys(OPEN);
    assert!(work.bounds("surround-with-popup").is_some());
    work.read(|view, _| {
        assert_eq!(view.owned_popup(), Some(&Owned::SurroundWith));
        assert_eq!(view.popup.as_ref().unwrap().state.items.len(), 9);
    });
    work.keys("3");
    assert_eq!(
        work.text(id),
        "try {\n    read(value);\n} catch (error) {\n    \n}\n"
    );
    work.read(|view, _| {
        let doc = view.documents.active().unwrap();
        let selection = doc.selections.selections[0].range();
        assert_eq!(
            doc.buffer
                .as_ref()
                .unwrap()
                .slice(selection)
                .unwrap()
                .to_string(),
            "error"
        );
        assert!(view.owned_popup().is_none());
    });
    work.keys("cmd-z");
    assert_eq!(work.text(id), source);
    assert!(!work.read(|view, _| view.documents.active().unwrap().history.can_undo()));
}

#[gpui::test]
fn action_registration_follows_the_active_script_document(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    for file in ["test.ts", "test.tsx", "test.js", "test.jsx", "test.json"] {
        let script = file != "test.json";
        let path = work.write(file, if script { "read();" } else { "{}" });
        work.open(&path);
        work.read(|view, _| {
            assert_eq!(view.action_context().script_document, script, "{file}");
            assert_eq!(
                ActionId::SurroundWith
                    .spec()
                    .enabled(&view.action_context(), true),
                script,
                "{file}"
            );
        });
        work.keys(OPEN);
        assert_eq!(
            work.bounds("surround-with-popup").is_some(),
            script,
            "{file}"
        );
        if script {
            work.keys("escape");
        }
    }
}

#[gpui::test]
fn popup_flips_above_the_caret_at_the_bottom_of_the_editor(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    work.visual
        .simulate_resize(size(length(850.), length(570.)));
    let source = "read();\n".repeat(60);
    let file = work.write("sample.ts", &source);
    work.open(&file);
    let byte = source.len() - "read();\n".len();
    work.update(|view, _, cx| view.select_at(byte, false, false, cx));
    work.settle();
    work.keys(OPEN);
    let panel = work.bounds("surround-with-popup").unwrap();
    let (anchor, area) =
        work.update(|view, window, cx| view.caret_anchor_rect(byte, window, cx).unwrap());
    assert!(anchor.y + anchor.height > area.y + area.height - f32::from(panel.size.height));
    assert!(
        f32::from(panel.bottom()) <= anchor.y,
        "{panel:?}, {anchor:?}"
    );
}

#[gpui::test]
fn filter_paints_marked_text_and_composition_keys_do_not_accept_or_close(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    let file = work.write("sample.ts", "read(value);");
    let id = work.open(&file);
    work.keys(OPEN);
    work.mark("tiếng");
    work.update(|view, window, cx| {
        assert_eq!(view.line_input.as_ref().unwrap().text(), "tiếng");
        let mark = view
            .bounds_for_range(0..5, view.input.line_bounds.unwrap(), window, cx)
            .unwrap();
        let a = cx.global::<ThemeAdapter>();
        let origin = point(
            mark.origin.x,
            mark.bottom() - length(a.scales.border.hairline),
        );
        let underline = Bounds::from_corners(
            window.pixel_snap_point(origin),
            window.pixel_snap_point(mark.bottom_right()),
        )
        .scale(window.scale_factor());
        assert!(window.painted_quads().iter().any(|quad| {
            quad.background == color(a.theme.color.text_primary).into() && quad.bounds == underline
        }));
    });
    work.keys("tab");
    assert!(work.read(|view, _| view.input_composition().is_some()));
    assert_eq!(work.text(id), "read(value);");
    work.keys("escape");
    work.read(|view, _| {
        assert_eq!(view.owned_popup(), Some(&Owned::SurroundWith));
        assert!(view.input_composition().is_none());
        assert!(view.line_input.as_ref().unwrap().text().is_empty());
    });
    // This query matches a wrapper, so the first Enter must only commit the mark.
    work.mark("catch");
    work.keys("enter");
    work.read(|view, _| {
        assert_eq!(view.owned_popup(), Some(&Owned::SurroundWith));
        assert!(view.input_composition().is_none());
        assert_eq!(
            view.line_input.as_ref().unwrap().buffer.serialize(),
            "catch"
        );
    });
    assert_eq!(work.text(id), "read(value);");
    work.keys("enter");
    assert!(work.text(id).contains("catch (error)"));
}

#[gpui::test]
fn jsx_tag_names_mirror_native_marked_text_when_it_commits(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    let source = "const view = <section><section>Forecast</section></section>;";
    let file = work.write("sample.tsx", source);
    let id = work.open(&file);
    let child = "<section>Forecast</section>";
    let start = source.find(child).unwrap();
    work.update(|view, _, cx| {
        view.select_at(start, false, false, cx);
        view.select_at(start + child.len(), true, false, cx);
    });
    work.keys(OPEN);
    work.read(|view, _| {
        let items = &view.popup.as_ref().unwrap().state.items;
        assert!(items[..9].iter().all(|item| !item.enabled));
        assert!(items[9].enabled);
    });
    work.keys("0");
    assert_eq!(
        work.text(id),
        source.replace(child, &format!("<div>{child}</div>"))
    );
    work.mark("tiếng");
    work.read(|view, _| {
        let (preview, _, record) = view.editor_snapshot().unwrap();
        assert_eq!(
            preview.serialize(),
            source.replace(child, &format!("<tiếng>{child}</div>"))
        );
        let snippet = view.documents.active().unwrap().snippet.as_ref().unwrap();
        let painted = snippet.paint_ranges(0..preview.len_bytes(), record.as_ref());
        assert_eq!(painted.active.len(), 2);
    });
    assert!(work.text(id).contains("<div>"));
    work.update(|view, window, cx| view.unmark_text(window, cx));
    assert_eq!(
        work.text(id),
        source.replace(child, &format!("<tiếng>{child}</tiếng>"))
    );
    work.keys("tab");
    work.read(|view, _| {
        let doc = view.documents.active().unwrap();
        let end = doc
            .buffer
            .as_ref()
            .unwrap()
            .to_string()
            .find("</tiếng>")
            .unwrap()
            + "</tiếng>".len();
        assert_eq!(doc.selections.selections, [Selection::caret(end)]);
        assert!(doc.snippet.is_none());
    });
}

#[gpui::test]
fn two_selections_are_each_wrapped_and_one_undo_restores_both(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    let source = "first();\nmiddle();\nsecond();\n";
    let file = work.write("sample.ts", source);
    let id = work.open(&file);
    let selected: Vec<_> = ["first();", "second();"]
        .map(|text| {
            let anchor = source.find(text).unwrap();
            Selection {
                anchor,
                head: anchor + text.len(),
            }
        })
        .to_vec();
    work.update(|view, _, cx| {
        view.documents.get_mut(id).unwrap().selections.selections = selected.clone();
        cx.notify();
    });
    work.keys(OPEN);
    assert_eq!(
        work.read(|view, _| view.owned_popup().cloned()),
        Some(Owned::SurroundWith)
    );
    work.keys("3");
    assert_eq!(
        work.text(id),
        "try {\n    first();\n} catch (error) {\n    \n}\nmiddle();\ntry {\n    second();\n} catch (error) {\n    \n}\n"
    );
    work.read(|view, _| {
        let doc = view.documents.active().unwrap();
        let buffer = doc.buffer.as_ref().unwrap();
        let stops: Vec<_> = doc
            .selections
            .selections
            .iter()
            .map(|selection| buffer.slice(selection.range()).unwrap().to_string())
            .collect();
        assert_eq!(stops, ["error", "error"]);
    });
    work.keys("cmd-z");
    assert_eq!(work.text(id), source);
    work.read(|view, _| {
        let doc = view.documents.active().unwrap();
        assert!(!doc.history.can_undo());
        assert_eq!(doc.selections.selections, selected);
    });
}

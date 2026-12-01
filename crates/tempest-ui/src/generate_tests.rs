use gpui::{Bounds, EntityInputHandler, TestAppContext, point, size};

use crate::{
    owned_popup::Owned,
    refactor_test_support::Workbench,
    state::generate::Command,
    theme_adapter::{ThemeAdapter, color, length},
};

#[gpui::test]
fn generate_rows_follow_the_class_body_and_test_path(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    let source = "class Account {\n    _name: string;\n}\n";
    let file = work.write("account.ts", source);
    work.open(&file);
    work.keys("cmd-n");
    work.read(|view, _| {
        let items = &view.popup.as_ref().unwrap().state.items;
        assert_eq!(items.len(), 1);
        assert!(items[0].text.starts_with("Test File… · "));
        assert!(!items[0].enabled);
    });
    work.keys("escape");
    work.update(|view, _, cx| {
        view.select_at(source.find("_name").unwrap(), false, false, cx);
    });
    work.settle();
    work.keys("cmd-n");
    work.read(|view, _| {
        let items = &view.popup.as_ref().unwrap().state.items;
        assert_eq!(items.len(), Command::ALL.len());
        for (item, command) in items.iter().zip(Command::ALL) {
            assert!(item.text.starts_with(command.title()));
            assert!(!item.enabled && item.text.contains(" · "));
        }
    });
    work.keys("escape");
    let test = work.write("account.test.ts", "test('loads', () => {});");
    work.open(&test);
    work.keys("cmd-n");
    work.read(|view, _| {
        let items = &view.popup.as_ref().unwrap().state.items;
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].text, "Nothing to generate here");
    });
}

#[gpui::test]
fn generate_filter_paints_marked_text_and_keeps_composition_keys_in_the_query(
    cx: &mut TestAppContext,
) {
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    let file = work.write("account.ts", "class Account {}");
    let id = work.open(&file);
    work.keys("cmd-n");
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
    work.keys("escape");
    work.read(|view, _| {
        assert_eq!(view.owned_popup(), Some(&Owned::Generate));
        assert!(view.input_composition().is_none());
        assert!(view.line_input.as_ref().unwrap().text().is_empty());
    });
    work.mark("Test");
    work.keys("enter");
    work.read(|view, _| {
        assert_eq!(view.owned_popup(), Some(&Owned::Generate));
        assert!(view.input_composition().is_none());
        assert_eq!(view.line_input.as_ref().unwrap().buffer.serialize(), "Test");
    });
    assert_eq!(work.text(id), "class Account {}");
}

#[gpui::test]
fn generate_popup_flips_above_a_caret_at_the_bottom(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    work.visual
        .simulate_resize(size(length(850.), length(570.)));
    let source = format!(
        "{}class Account {{ _name = ''; }}",
        "// account\n".repeat(60)
    );
    let file = work.write("account.ts", &source);
    work.open(&file);
    let byte = source.find("_name").unwrap();
    work.update(|view, _, cx| view.select_at(byte, false, false, cx));
    work.settle();
    work.keys("cmd-n");
    let panel = work.bounds("generate-popup").unwrap();
    let (anchor, area) =
        work.update(|view, window, cx| view.caret_anchor_rect(byte, window, cx).unwrap());
    assert!(anchor.y + anchor.height > area.y + area.height - f32::from(panel.size.height));
    assert!(
        f32::from(panel.bottom()) <= anchor.y,
        "{panel:?}, {anchor:?}"
    );
}

use crate::{
    input::tests::{setup, state},
    state::actions::ActionId,
    state::column::ColumnBlock,
};
use gpui::{ClipboardItem, TestAppContext, VisualTestContext};
use tempest_text::{Selection, SelectionSet};

fn copy_text(v: &mut VisualTestContext, text: &str) {
    v.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.into())));
}

#[gpui::test]
fn cmd_v_reindents_a_block_and_one_undo_restores_the_document(cx: &mut TestAppContext) {
    let original = "    end";
    let (_temp, owner, mut v) = setup(cx, original.as_bytes());
    owner.update(&mut v, |view, cx| view.select_at(4, false, false, cx));
    copy_text(&mut v, "one\n  two\n    three\n");
    v.simulate_keystrokes("cmd-v");
    assert!(
        state(&owner, &v).0 == "    one\n    two\n      three\n    end",
        "paste did not align to the caret indentation"
    );
    v.simulate_keystrokes("cmd-z");
    let (text, selection) = state(&owner, &v);
    assert!(text == original, "one undo did not restore the document");
    assert_eq!(selection, Selection::caret(4));
}

#[gpui::test]
fn a_whole_line_copy_pasted_into_a_deeper_block_lands_above_at_that_blocks_indent(
    cx: &mut TestAppContext,
) {
    let original = "  one\n    two\n";
    let (_temp, owner, mut v) = setup(cx, original.as_bytes());
    v.simulate_keystrokes("cmd-c");
    owner.update(&mut v, |view, cx| view.select_at(11, false, false, cx));
    v.simulate_keystrokes("cmd-v");
    assert!(
        state(&owner, &v).0 == "  one\n    one\n    two\n",
        "linewise paste did not insert above the caret at the landing line's indentation"
    );
    v.simulate_keystrokes("cmd-z");
    assert!(
        state(&owner, &v).0 == original,
        "one undo did not restore the document"
    );
}

#[gpui::test]
fn column_block_paste_is_not_adjusted(cx: &mut TestAppContext) {
    let original = "    first\n    second";
    let (_temp, owner, mut v) = setup(cx, original.as_bytes());
    owner.update(&mut v, |view, cx| {
        view.set_column_block(
            ColumnBlock {
                anchor: (0, 4),
                head: (1, 4),
                set: SelectionSet {
                    selections: vec![Selection::caret(14), Selection::caret(4)],
                },
                virtual_cells: vec![0, 0],
                remeasure_corners: false,
            },
            false,
            cx,
        );
    });
    copy_text(&mut v, "one\n  two\n    three");
    v.simulate_keystrokes("cmd-v");
    assert!(
        state(&owner, &v).0 == "    one\n  two\n    threefirst\n    one\n  two\n    threesecond",
        "column paste changed the clipboard text"
    );
    v.simulate_keystrokes("cmd-z");
    assert!(
        state(&owner, &v).0 == original,
        "one undo did not restore the document"
    );
}

#[gpui::test]
fn paste_into_a_text_field_is_verbatim(cx: &mut TestAppContext) {
    let original = "    end";
    let (_temp, owner, mut v) = setup(cx, original.as_bytes());
    copy_text(&mut v, "one\n  two");
    v.simulate_keystrokes("cmd-f cmd-v");
    owner.read_with(&v, |view, _| {
        assert!(
            view.find.as_ref().unwrap().query.text() == "one   two",
            "paste changed the spaces in the query"
        );
    });
    assert!(
        state(&owner, &v).0 == original,
        "text field paste edited the document"
    );
}

#[gpui::test]
fn alt_shift_cmd_v_pastes_verbatim_in_one_undo_step(cx: &mut TestAppContext) {
    let original = "    end";
    let (_temp, owner, mut v) = setup(cx, original.as_bytes());
    owner.update(&mut v, |view, cx| view.select_at(4, false, false, cx));
    copy_text(&mut v, "one\n  two\n    three\n");
    v.simulate_keystrokes("alt-shift-cmd-v");
    assert!(
        state(&owner, &v).0 == "    one\n  two\n    three\nend",
        "Paste Simple did not insert the verbatim block"
    );
    v.simulate_keystrokes("cmd-z");
    let (text, selection) = state(&owner, &v);
    assert!(text == original, "one undo did not restore the document");
    assert_eq!(selection, Selection::caret(4));
}

#[gpui::test]
fn paste_simple_in_a_text_field_matches_paste(cx: &mut TestAppContext) {
    let original = "    end";
    let (_temp, owner, mut v) = setup(cx, original.as_bytes());
    copy_text(&mut v, "one\n  two");
    v.simulate_keystrokes("cmd-f cmd-v");
    let query = |view: &crate::foundation::Foundation| view.find.as_ref().unwrap().query.text();
    let pasted = owner.read_with(&v, |view, _| query(view));
    assert!(pasted == "one   two", "Paste did not fill the Find query");
    v.simulate_keystrokes("cmd-a backspace alt-shift-cmd-v");
    assert!(
        owner.read_with(&v, |view, _| query(view)) == pasted,
        "Paste Simple differed from Paste in the Find query"
    );
    assert!(
        state(&owner, &v).0 == original,
        "paste into Find edited the document"
    );
}

#[gpui::test]
fn paste_simple_does_nothing_while_the_dock_has_focus(cx: &mut TestAppContext) {
    let original = "    end";
    let (_temp, owner, mut v) = setup(cx, original.as_bytes());
    copy_text(&mut v, "paste");
    v.simulate_keystrokes("cmd-4");
    owner.read_with(&v, |view, _| {
        assert!(view.dock_focused() && view.text_target().is_none());
        assert!(
            !ActionId::PasteSimple
                .spec()
                .enabled(&view.action_context(), true)
        );
    });
    v.simulate_keystrokes("alt-shift-cmd-v");
    assert!(
        state(&owner, &v).0 == original,
        "the dock shortcut edited the document"
    );
}

#[gpui::test]
fn paste_simple_of_a_whole_line_copy_inserts_it_above_verbatim(cx: &mut TestAppContext) {
    let original = "  one\n    two\n";
    let (_temp, owner, mut v) = setup(cx, original.as_bytes());
    v.simulate_keystrokes("cmd-c");
    owner.update(&mut v, |view, cx| view.select_at(11, false, false, cx));
    v.simulate_keystrokes("alt-shift-cmd-v");
    assert!(
        state(&owner, &v).0 == "  one\n  one\n    two\n",
        "Paste Simple did not insert the copied line above, unchanged"
    );
    v.simulate_keystrokes("cmd-z");
    assert!(
        state(&owner, &v).0 == original,
        "one undo did not restore the document"
    );
}

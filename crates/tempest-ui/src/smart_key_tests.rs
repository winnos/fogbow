use crate::{
    foundation::Foundation,
    input::tests::{setup, state},
};
use gpui::{Entity, EntityInputHandler, TestAppContext, VisualTestContext};
use tempest_text::{Selection, SelectionSet};

fn select(owner: &Entity<Foundation>, v: &mut VisualTestContext, selections: Vec<Selection>) {
    owner.update(v, |s, cx| {
        let doc = s
            .documents
            .active
            .and_then(|id| s.documents.get_mut(id))
            .unwrap();
        doc.selections = SelectionSet { selections };
        doc.selections.normalize();
        s.reset_caret(cx);
    });
}
#[gpui::test]
fn typing_a_paren_inserts_its_closer_with_the_caret_inside(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"");
    for (key, expected) in [("(", "()"), ("[", "([])"), ("{", "([{}])")] {
        v.simulate_input(key);
        assert_eq!(state(&o, &v).0, expected);
    }
    assert_eq!(state(&o, &v).1.head, 3);
}
#[gpui::test]
fn closer_is_not_inserted_before_a_word_character(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"word");
    v.simulate_input("(");
    assert_eq!(state(&o, &v).0, "(word");
}
#[gpui::test]
fn apostrophe_after_a_letter_inserts_one_quote(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"a");
    v.simulate_keystrokes("end");
    v.simulate_input("'");
    assert_eq!(state(&o, &v).0, "a'");
}
#[gpui::test]
fn quote_inside_an_open_string_on_the_line_is_not_paired(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"\"a ");
    v.simulate_keystrokes("end");
    v.simulate_input("'");
    assert_eq!(state(&o, &v).0, "\"a '");
}
#[gpui::test]
fn quote_pairing_is_the_same_before_and_after_the_parse_finishes(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"");
    for parked in [false, true] {
        v.simulate_keystrokes("cmd-a backspace");
        for key in ["\"", "a", "'", "\""] {
            v.simulate_input(key);
            if parked {
                v.run_until_parked();
            }
        }
        assert_eq!(state(&o, &v).0, "\"a'\"");
    }
}
#[gpui::test]
fn typing_the_closer_moves_over_the_inserted_one(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"");
    v.simulate_input("(");
    v.simulate_input(")");
    assert_eq!(state(&o, &v), ("()".into(), Selection::caret(2)));
    o.read_with(&v, |s, _| {
        assert_eq!(s.documents.active().unwrap().version, 1)
    });
}
#[gpui::test]
fn typing_a_closer_before_a_hand_written_one_inserts_it(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b")");
    v.simulate_input(")");
    assert_eq!(state(&o, &v).0, "))");
}
#[gpui::test]
fn tab_moves_over_the_inserted_closer(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"");
    v.simulate_input("(");
    v.simulate_keystrokes("tab");
    assert_eq!(state(&o, &v), ("()".into(), Selection::caret(2)));
}
#[gpui::test]
fn backspace_inside_an_empty_inserted_pair_removes_both(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"");
    v.simulate_input("(");
    v.simulate_keystrokes("backspace");
    assert_eq!(state(&o, &v).0, "");
}
#[gpui::test]
fn moving_away_ends_the_type_over(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"");
    v.simulate_input("(");
    v.simulate_keystrokes("left right");
    v.simulate_input(")");
    assert_eq!(state(&o, &v).0, "())");
}
#[gpui::test]
fn pointer_away_and_back_ends_the_type_over(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"");
    v.simulate_input("(");
    o.update(&mut v, |s, cx| {
        s.select_at(0, false, false, cx);
        s.select_at(1, false, false, cx);
    });
    v.simulate_input(")");
    assert_eq!(state(&o, &v).0, "())");
}
#[gpui::test]
fn pairs_are_inserted_at_every_caret(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"\n\n");
    v.simulate_keystrokes("alt-cmd-down alt-cmd-down");
    v.simulate_input("(");
    assert_eq!(state(&o, &v).0, "()\n()\n()");
    v.simulate_input("x");
    v.simulate_input(")");
    assert_eq!(state(&o, &v).0, "(x)\n(x)\n(x)");
}
#[gpui::test]
fn settings_turn_bracket_and_quote_pairs_off_independently(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"");
    for (brackets, quotes, key, expected) in [
        (false, true, "(", "("),
        (false, true, "\"", "\"\""),
        (true, false, "(", "()"),
        (true, false, "\"", "\""),
    ] {
        v.simulate_keystrokes("cmd-a backspace");
        o.update(&mut v, |s, _| {
            s.settings.auto_closing_brackets = brackets;
            s.settings.auto_closing_quotes = quotes;
        });
        v.simulate_input(key);
        assert_eq!(state(&o, &v).0, expected);
    }
}
#[gpui::test]
fn composition_commit_of_a_bracket_is_not_paired(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"");
    v.simulate_input("x");
    assert_eq!(state(&o, &v).0, "x");
    v.update(|w, app| {
        o.update(app, |s, cx| {
            s.replace_and_mark_text_in_range(None, "(", None, w, cx)
        })
    });
    v.simulate_input("(");
    assert_eq!(state(&o, &v).0, "x(");
}
#[gpui::test]
fn backspace_reconstruction_inside_a_pair_yields_tiếng_between_the_brackets(
    cx: &mut TestAppContext,
) {
    let (_t, o, mut v) = setup(cx, b"");
    v.simulate_input("(");
    v.simulate_keystrokes("t i e backspace");
    v.simulate_input("ê");
    v.simulate_keystrokes("n backspace backspace");
    v.simulate_input("ến");
    v.simulate_keystrokes("g");
    assert_eq!(state(&o, &v).0, "(tiếng)");
    v.simulate_input(")");
    assert_eq!(state(&o, &v).0, "(tiếng)");
}
#[gpui::test]
fn pair_and_its_content_undo_in_the_expected_steps(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"");
    v.simulate_input("(");
    v.simulate_input("word");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&o, &v).0, "()");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&o, &v).0, "");
    v.simulate_keystrokes("cmd-shift-z cmd-shift-z");
    assert_eq!(state(&o, &v).0, "(word)");
    v.simulate_input(")");
    assert_eq!(state(&o, &v).0, "(word))");
}
#[gpui::test]
fn paired_backspace_keeps_a_caret_at_the_start_of_the_buffer(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"\n");
    v.simulate_keystrokes("end down");
    v.simulate_input("(");
    select(&o, &mut v, vec![Selection::caret(2), Selection::caret(0)]);
    // Adding the unmoved secondary must not affect the primary pair.
    v.simulate_keystrokes("backspace");
    assert_eq!(state(&o, &v).0, "\n");
}
#[gpui::test]
fn nested_pairs_shift_and_backspace_at_every_caret(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"\n");
    v.simulate_keystrokes("alt-cmd-down");
    v.simulate_input("(");
    v.simulate_input("[");
    v.simulate_keystrokes("backspace");
    assert_eq!(state(&o, &v).0, "()\n()");
    v.simulate_input(")");
    assert_eq!(state(&o, &v).0, "()\n()");
}

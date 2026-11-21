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
#[gpui::test]
fn typing_a_quote_over_a_selection_wraps_it_and_keeps_it_selected(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"word");
    v.simulate_keystrokes("cmd-a");
    v.simulate_input("\"");
    assert_eq!(
        state(&o, &v),
        ("\"word\"".into(), Selection { anchor: 1, head: 5 })
    );
}
#[gpui::test]
fn wrap_applies_to_every_selection(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"one two three");
    select(
        &o,
        &mut v,
        vec![
            Selection {
                anchor: 8,
                head: 13,
            },
            Selection { anchor: 0, head: 3 },
            Selection { anchor: 4, head: 7 },
        ],
    );
    v.simulate_input("(");
    assert_eq!(state(&o, &v).0, "(one) (two) (three)");
    o.read_with(&v, |s, _| {
        assert_eq!(
            s.documents.active().unwrap().selections.selections,
            vec![
                Selection {
                    anchor: 13,
                    head: 18
                },
                Selection { anchor: 1, head: 4 },
                Selection {
                    anchor: 7,
                    head: 10
                }
            ]
        )
    });
}
#[gpui::test]
fn wrap_off_replaces_the_selection(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"word");
    o.update(&mut v, |s, _| s.settings.auto_surround = false);
    v.simulate_keystrokes("cmd-a");
    v.simulate_input("(");
    assert_eq!(state(&o, &v).0, "(");
}
#[gpui::test]
fn wrap_is_one_undo_step(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"word");
    v.simulate_keystrokes("cmd-a");
    v.simulate_input("(");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&o, &v).0, "word");
    v.simulate_keystrokes("cmd-shift-z");
    assert_eq!(state(&o, &v).0, "(word)");
}
#[gpui::test]
fn wrapping_keeps_backward_selections_and_pairs_at_empty_carets(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"one\n");
    select(
        &o,
        &mut v,
        vec![Selection { anchor: 3, head: 0 }, Selection::caret(4)],
    );
    v.simulate_input("[");
    assert_eq!(state(&o, &v).0, "[one]\n[]");
    assert_eq!(state(&o, &v).1, Selection { anchor: 4, head: 1 });
}
#[gpui::test]
fn enter_keeps_the_current_indentation(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"  value");
    v.simulate_keystrokes("end enter");
    assert_eq!(state(&o, &v).0, "  value\n  ");
}
#[gpui::test]
fn enter_after_an_open_brace_adds_one_unit(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"  if (ok) {");
    v.simulate_keystrokes("end enter");
    assert_eq!(state(&o, &v).0, "  if (ok) {\n      ");
}
#[gpui::test]
fn enter_between_braces_opens_a_middle_line_and_drops_the_closer(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"  {}");
    select(&o, &mut v, vec![Selection::caret(3)]);
    v.simulate_keystrokes("enter");
    assert_eq!(
        state(&o, &v),
        ("  {\n      \n  }".into(), Selection::caret(10))
    );
}
#[gpui::test]
fn enter_uses_tabs_under_indent_style_tab(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"\t{");
    o.update(&mut v, |s, _| {
        s.documents.get_mut(1).unwrap().editorconfig =
            Some(tempest_project::editorconfig::EditorConfig {
                insert_spaces: Some(false),
                ..Default::default()
            })
    });
    v.simulate_keystrokes("end enter");
    assert_eq!(state(&o, &v).0, "\t{\n\t\t");
}
#[gpui::test]
fn closing_brace_on_a_blank_line_lines_up_with_its_opener(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"  {\n      ");
    v.simulate_keystrokes("cmd-down");
    v.simulate_input("}");
    assert_eq!(state(&o, &v).0, "  {\n  }");
}
#[gpui::test]
fn enter_at_three_carets_indents_each_line_by_its_own_rule(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"{\n  value\n    [");
    select(
        &o,
        &mut v,
        vec![
            Selection::caret(15),
            Selection::caret(1),
            Selection::caret(9),
        ],
    );
    v.simulate_keystrokes("enter");
    assert_eq!(state(&o, &v).0, "{\n    \n  value\n  \n    [\n        ");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&o, &v).0, "{\n  value\n    [");
}
#[gpui::test]
fn auto_indent_off_inserts_a_bare_line_break(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"  {}");
    o.update(&mut v, |s, _| s.settings.auto_indent = false);
    select(&o, &mut v, vec![Selection::caret(3)]);
    v.simulate_keystrokes("enter");
    assert_eq!(state(&o, &v).0, "  {\n}");
}
#[gpui::test]
fn enter_in_a_large_file_still_indents(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"  {");
    o.update(&mut v, |s, _| {
        let doc = s.documents.get_mut(1).unwrap();
        doc.mode = crate::state::file_policy::FileMode::Large {
            size_bytes: 20_000_001,
        };
        doc.syntax = Default::default();
    });
    v.simulate_keystrokes("end enter");
    assert_eq!(state(&o, &v).0, "  {\n      ");
}
#[gpui::test]
fn closing_brackets_use_the_matching_depth_and_keep_tracked_type_over(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"  ");
    v.simulate_keystrokes("end");
    v.simulate_input("{");
    v.simulate_keystrokes("enter");
    assert_eq!(state(&o, &v).0, "  {\n      \n  }");
    v.simulate_input("}");
    assert_eq!(state(&o, &v).0, "  {\n  }\n  }");
    v.simulate_keystrokes("cmd-a backspace");
    v.simulate_input("(");
    v.simulate_input(")");
    assert_eq!(state(&o, &v).0, "()");
}
#[gpui::test]
fn closing_bracket_before_nonwhitespace_does_not_reindent(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"{\n    value");
    select(&o, &mut v, vec![Selection::caret(6)]);
    v.simulate_input("}");
    assert_eq!(state(&o, &v).0, "{\n    }value");
}
#[gpui::test]
fn quote_before_a_word_character_is_not_paired(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc");
    v.simulate_input("\"");
    assert_eq!(state(&o, &v).0, "\"abc");
}
#[gpui::test]
fn quote_after_an_underscore_or_digit_is_not_paired(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"x_ 1");
    select(&o, &mut v, vec![Selection::caret(2), Selection::caret(4)]);
    v.simulate_input("'");
    assert_eq!(state(&o, &v).0, "x_' 1'");
}
#[gpui::test]
fn quote_after_a_closed_string_is_paired(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"'a' ");
    v.simulate_keystrokes("end");
    v.simulate_input("\"");
    assert_eq!(state(&o, &v), ("'a' \"\"".into(), Selection::caret(5)));
}
#[gpui::test]
fn escaped_quote_keeps_the_string_open(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"\"a\\\" ");
    v.simulate_keystrokes("end");
    v.simulate_input("'");
    assert_eq!(state(&o, &v).0, "\"a\\\" '");
}
#[gpui::test]
fn typing_the_quote_again_types_over_the_inserted_closer(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"");
    v.simulate_input("`");
    v.simulate_input("`");
    assert_eq!(state(&o, &v), ("``".into(), Selection::caret(2)));
}
#[gpui::test]
fn quote_pairs_only_at_carets_where_the_text_rule_allows(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"a\n\nb");
    select(
        &o,
        &mut v,
        vec![
            Selection::caret(1),
            Selection::caret(2),
            Selection::caret(3),
        ],
    );
    v.simulate_input("\"");
    assert_eq!(state(&o, &v).0, "a\"\n\"\"\n\"b");
}
#[gpui::test]
fn wrapping_a_multi_line_selection_keeps_it_selected(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"ab\ncd");
    select(&o, &mut v, vec![Selection { anchor: 1, head: 4 }]);
    v.simulate_input("{");
    assert_eq!(
        state(&o, &v),
        ("a{b\nc}d".into(), Selection { anchor: 2, head: 5 })
    );
    v.simulate_keystrokes("cmd-z");
    assert_eq!(
        state(&o, &v),
        ("ab\ncd".into(), Selection { anchor: 1, head: 4 })
    );
}
#[gpui::test]
fn enter_between_parens_and_brackets_opens_a_middle_line(cx: &mut TestAppContext) {
    for (text, caret, expected) in [("f()", 2, "f(\n    \n)"), ("[]", 1, "[\n    \n]")] {
        let (_t, o, mut v) = setup(cx, text.as_bytes());
        select(&o, &mut v, vec![Selection::caret(caret)]);
        v.simulate_keystrokes("enter");
        assert_eq!(state(&o, &v).0, expected);
    }
}
#[gpui::test]
fn enter_after_an_open_brace_followed_by_spaces_still_indents(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"x = {  ");
    v.simulate_keystrokes("end enter");
    assert_eq!(state(&o, &v).0, "x = {  \n    ");
}
#[gpui::test]
fn enter_between_braces_in_a_crlf_file_writes_crlf(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"{}\r\n");
    select(&o, &mut v, vec![Selection::caret(1)]);
    v.simulate_keystrokes("enter");
    assert_eq!(state(&o, &v).0, "{\r\n    \r\n}\r\n");
}
#[gpui::test]
fn enter_in_an_empty_file_inserts_a_bare_line_break(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"");
    v.simulate_keystrokes("enter");
    assert_eq!(state(&o, &v), ("\n".into(), Selection::caret(1)));
}

#[gpui::test]
fn save_cleanup_merges_carets_before_paired_typing(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"x   \n");
    select(&o, &mut v, vec![Selection::caret(2), Selection::caret(3)]);
    o.update(&mut v, |s, _| {
        let id = s.documents.active.unwrap();
        s.documents.get_mut(id).unwrap().editorconfig =
            Some(tempest_project::editorconfig::EditorConfig {
                trim_trailing_whitespace: Some(true),
                ..Default::default()
            });
    });
    v.simulate_keystrokes("cmd-s");
    v.run_until_parked();
    o.read_with(&v, |s, _| {
        assert_eq!(
            s.documents.active().unwrap().selections,
            SelectionSet::caret(1)
        );
    });
    v.simulate_input("(");
    assert_eq!(state(&o, &v), ("x()\n".into(), Selection::caret(2)));
    v.simulate_input(")");
    assert_eq!(state(&o, &v), ("x()\n".into(), Selection::caret(3)));
}

#[gpui::test]
fn save_cleanup_preserves_a_later_secondary_pair(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"x    \n\n");
    select(&o, &mut v, [0, 1, 2, 6].map(Selection::caret).to_vec());
    v.simulate_input("(");
    assert_eq!(state(&o, &v).0, "(x() ()   \n()\n");
    select(&o, &mut v, [1, 8, 9, 12].map(Selection::caret).to_vec());
    o.update(&mut v, |s, _| {
        s.documents
            .get_mut(s.documents.active.unwrap())
            .unwrap()
            .editorconfig = Some(tempest_project::editorconfig::EditorConfig {
            trim_trailing_whitespace: Some(true),
            ..Default::default()
        });
    });
    v.simulate_keystrokes("cmd-s");
    v.run_until_parked();
    v.simulate_input(")");
    assert_eq!(state(&o, &v).0, "()x() ())\n()\n");
}

use crate::{
    foundation::Foundation,
    input::tests::{setup, state},
    state::actions::ActionId,
};
use gpui::{ClipboardItem, Entity, EntityInputHandler, TestAppContext, VisualTestContext};
use tempest_text::{Selection, SelectionSet};

fn selections(owner: &Entity<Foundation>, v: &mut VisualTestContext, selections: &[Selection]) {
    owner.update(v, |s, cx| {
        s.documents
            .active
            .and_then(|id| s.documents.get_mut(id))
            .unwrap()
            .selections = SelectionSet {
            selections: selections.to_vec(),
        };
        s.reset_caret(cx);
    });
    v.run_until_parked();
}
fn carets(owner: &Entity<Foundation>, v: &mut VisualTestContext, offsets: &[usize]) {
    selections(
        owner,
        v,
        &offsets
            .iter()
            .map(|p| Selection::caret(*p))
            .collect::<Vec<_>>(),
    );
}
fn clipboard(v: &mut VisualTestContext) -> String {
    v.update(|_, cx| {
        cx.read_from_clipboard()
            .and_then(|c| c.text())
            .unwrap_or_default()
    })
}
fn put(v: &mut VisualTestContext, text: &str) {
    v.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.into())));
}
#[gpui::test]
fn cutting_an_empty_only_line_keeps_the_document_clean(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"");
    v.simulate_keystrokes("cmd-x");
    o.read_with(&v, |s, _| {
        let doc = s.documents.active().unwrap();
        assert_eq!(doc.version, 0);
        assert!(!doc.dirty);
        assert!(!doc.history.can_undo());
    });
}
#[gpui::test]
fn copy_with_no_selection_copies_the_whole_line(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"one\ntwo");
    carets(&o, &mut v, &[1]);
    v.simulate_keystrokes("cmd-c");
    assert_eq!(clipboard(&mut v), "one\n");
    assert_eq!(state(&o, &v).0, "one\ntwo");
}
#[gpui::test]
fn cut_with_no_selection_removes_the_line(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"one\ntwo");
    v.simulate_keystrokes("cmd-x");
    assert_eq!(clipboard(&mut v), "one\n");
    assert_eq!(state(&o, &v).0, "two");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&o, &v).0, "one\ntwo");
}
#[gpui::test]
fn pasting_a_copied_line_inserts_it_above_the_current_line(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"one\ntwo");
    v.simulate_keystrokes("cmd-c");
    carets(&o, &mut v, &[5]);
    v.simulate_keystrokes("cmd-v");
    assert_eq!(state(&o, &v), ("one\none\ntwo".into(), Selection::caret(9)));
}
#[gpui::test]
fn line_wise_copy_at_three_carets_pastes_one_line_above_each(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"a\nb\nc");
    carets(&o, &mut v, &[4, 0, 2]);
    v.simulate_keystrokes("cmd-c cmd-v");
    assert_eq!(clipboard(&mut v), "a\nb\nc\n");
    assert_eq!(state(&o, &v).0, "a\na\nb\nb\nc\nc");
    assert_eq!(state(&o, &v).1.head, 10);
}
#[gpui::test]
fn line_wise_copy_of_two_lines_pasted_at_three_carets_inserts_the_block_above_each(
    cx: &mut TestAppContext,
) {
    let (_t, o, mut v) = setup(cx, b"a\nb\nc");
    carets(&o, &mut v, &[0, 2]);
    v.simulate_keystrokes("cmd-c");
    carets(&o, &mut v, &[4, 0, 2]);
    v.simulate_keystrokes("cmd-v");
    assert_eq!(state(&o, &v).0, "a\nb\na\na\nb\nb\na\nb\nc");
}
#[gpui::test]
fn two_carets_on_one_line_copy_it_once(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc\nx");
    carets(&o, &mut v, &[2, 0]);
    v.simulate_keystrokes("cmd-c");
    assert_eq!(clipboard(&mut v), "abc\n");
}
#[gpui::test]
fn line_wise_paste_is_ignored_when_another_app_changed_the_clipboard(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc");
    v.simulate_keystrokes("cmd-c");
    let metadata = v.update(|_, cx| {
        cx.read_from_clipboard()
            .unwrap()
            .metadata()
            .unwrap()
            .clone()
    });
    v.update(|_, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string_with_metadata(
            "X".into(),
            metadata,
        ))
    });
    carets(&o, &mut v, &[1]);
    v.simulate_keystrokes("cmd-v");
    assert_eq!(state(&o, &v).0, "aXbc");
}
#[gpui::test]
fn copy_with_three_selections_writes_three_lines(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"a b c");
    selections(
        &o,
        &mut v,
        &[
            Selection { anchor: 4, head: 5 },
            Selection { anchor: 0, head: 1 },
            Selection { anchor: 2, head: 3 },
        ],
    );
    v.simulate_keystrokes("cmd-c");
    assert_eq!(clipboard(&mut v), "a\nb\nc");
}
#[gpui::test]
fn paste_of_three_lines_at_three_carets_distributes_them(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"a b c");
    carets(&o, &mut v, &[4, 0, 2]);
    put(&mut v, "X\nY\nZ");
    v.simulate_keystrokes("cmd-v");
    assert_eq!(state(&o, &v).0, "Xa Yb Zc");
}
#[gpui::test]
fn paste_of_two_lines_at_three_carets_repeats_the_whole_text(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"a b c");
    carets(&o, &mut v, &[4, 0, 2]);
    put(&mut v, "X\nY");
    v.simulate_keystrokes("cmd-v");
    assert_eq!(state(&o, &v).0, "X\nYa X\nYb X\nYc");
}
#[gpui::test]
fn multi_caret_paste_is_one_undo_step(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"a b c");
    carets(&o, &mut v, &[4, 0, 2]);
    put(&mut v, "X\nY\nZ");
    v.simulate_keystrokes("cmd-v cmd-z");
    assert_eq!(state(&o, &v).0, "a b c");
    o.read_with(&v, |s, _| {
        assert_eq!(
            s.documents.active().unwrap().selections.selections,
            vec![
                Selection::caret(4),
                Selection::caret(0),
                Selection::caret(2)
            ]
        )
    });
}
#[gpui::test]
fn cut_is_disabled_on_a_read_only_document_and_copy_still_works(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc");
    o.update(&mut v, |s, cx| {
        s.documents
            .active
            .and_then(|id| s.documents.get_mut(id))
            .unwrap()
            .read_only_reason = Some("read only".into());
        cx.notify();
    });
    v.run_until_parked();
    put(&mut v, "sentinel");
    v.simulate_keystrokes("cmd-x");
    assert_eq!(state(&o, &v).0, "abc");
    assert_eq!(clipboard(&mut v), "sentinel");
    v.simulate_keystrokes("cmd-c");
    assert_eq!(clipboard(&mut v), "abc\n");
}
#[gpui::test]
fn copy_in_an_empty_palette_query_stays_disabled(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc");
    put(&mut v, "sentinel");
    v.simulate_keystrokes("shift-cmd-p cmd-c cmd-x");
    o.read_with(&v, |s, _| {
        assert!(!ActionId::Copy.spec().enabled(&s.action_context(), true));
        assert!(!ActionId::Cut.spec().enabled(&s.action_context(), true));
    });
    assert_eq!(clipboard(&mut v), "sentinel");
    assert_eq!(state(&o, &v).0, "abc");
}
#[gpui::test]
fn system_paste_uses_the_same_line_wise_rules(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc");
    v.simulate_keystrokes("cmd-c");
    let item = v.update(|_, cx| cx.read_from_clipboard().unwrap());
    v.update(|w, cx| o.update(cx, |s, cx| s.paste(item, w, cx)));
    assert_eq!(state(&o, &v).0, "abc\nabc");
}

#[gpui::test]
fn ordinary_paste_at_one_caret_keeps_a_trailing_line_break(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"x");
    put(&mut v, "a\n");
    v.simulate_keystrokes("cmd-v");
    assert_eq!(state(&o, &v).0, "a\nx");
}
#[gpui::test]
fn ordinary_multi_caret_paste_normalizes_crlf_before_mapping_carets(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"x y");
    carets(&o, &mut v, &[2, 0]);
    put(&mut v, "a\r\nb\r\nc");
    v.simulate_keystrokes("cmd-v");
    assert_eq!(state(&o, &v).0, "a\nb\ncx a\nb\ncy");
}

#[gpui::test]
fn copy_reference_writes_relative_path_and_line(cx: &mut TestAppContext) {
    let (t, o, mut v) = setup(cx, b"one\ntwo");
    o.update(&mut v, |s, _| {
        s.project_root = Some(t.path().canonicalize().unwrap())
    });
    carets(&o, &mut v, &[5]);
    v.simulate_keystrokes("alt-shift-cmd-c");
    assert_eq!(clipboard(&mut v), "a.ts:2");
}
#[gpui::test]
fn copy_reference_outside_the_project_is_absolute(cx: &mut TestAppContext) {
    let (t, o, mut v) = setup(cx, b"abc");
    o.update(&mut v, |s, _| s.project_root = Some(t.path().join("other")));
    v.simulate_keystrokes("alt-shift-cmd-c");
    assert_eq!(
        clipboard(&mut v),
        format!(
            "{}:1",
            t.path().canonicalize().unwrap().join("a.ts").display()
        )
    );
}
#[gpui::test]
fn copy_reference_with_three_carets_writes_three_lines(cx: &mut TestAppContext) {
    let (t, o, mut v) = setup(cx, b"aa\nbb\ncc");
    o.update(&mut v, |s, _| {
        s.project_root = Some(t.path().canonicalize().unwrap())
    });
    carets(&o, &mut v, &[7, 1, 4]);
    v.simulate_keystrokes("alt-shift-cmd-c");
    assert_eq!(clipboard(&mut v), "a.ts:1\na.ts:2\na.ts:3");
    carets(&o, &mut v, &[1, 0, 4]);
    v.simulate_keystrokes("alt-shift-cmd-c");
    assert_eq!(clipboard(&mut v), "a.ts:1\na.ts:2");
}

#[gpui::test]
fn shift_alt_down_duplicates_at_every_caret_in_one_undo_step(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"a\nb\nc");
    carets(&o, &mut v, &[4, 0, 2]);
    v.simulate_keystrokes("alt-shift-down");
    assert_eq!(state(&o, &v).0, "a\na\nb\nb\nc\nc");
    assert_eq!(state(&o, &v).1.head, 10);
    o.read_with(&v, |s, _| {
        assert_eq!(s.documents.active().unwrap().version, 1)
    });
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&o, &v).0, "a\nb\nc");
    o.read_with(&v, |s, _| {
        assert_eq!(
            s.documents.active().unwrap().selections.selections,
            vec![
                Selection::caret(4),
                Selection::caret(0),
                Selection::caret(2)
            ]
        )
    });
}

#[gpui::test]
fn alt_down_then_alt_up_restores_the_text(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc\ndef\nx");
    selections(&o, &mut v, &[Selection { anchor: 2, head: 0 }]);
    v.simulate_keystrokes("alt-down");
    assert_eq!(state(&o, &v).0, "def\nabc\nx");
    v.simulate_keystrokes("alt-up");
    assert_eq!(
        state(&o, &v),
        ("abc\ndef\nx".into(), Selection { anchor: 2, head: 0 })
    );
}

#[gpui::test]
fn tab_on_a_three_line_selection_indents_three_lines(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"a\nb\nc");
    v.simulate_keystrokes("cmd-a tab");
    assert_eq!(state(&o, &v).0, "    a\n    b\n    c");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&o, &v).0, "a\nb\nc");
}
#[gpui::test]
fn shift_tab_removes_one_unit_and_stops_at_column_zero(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"      a\n  b");
    v.simulate_keystrokes("cmd-a shift-tab");
    assert_eq!(state(&o, &v).0, "  a\nb");
    v.simulate_keystrokes("shift-tab shift-tab");
    assert_eq!(state(&o, &v).0, "a\nb");
}
#[gpui::test]
fn shift_tab_with_a_caret_outdents_its_line(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"    abc");
    carets(&o, &mut v, &[6]);
    v.simulate_keystrokes("shift-tab");
    assert_eq!(state(&o, &v), ("abc".into(), Selection::caret(2)));
}
#[gpui::test]
fn indent_uses_a_tab_under_indent_style_tab(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"a\nb");
    o.update(&mut v, |s, cx| {
        s.apply_settings(
            Ok(crate::state::settings::Settings {
                insert_spaces: false,
                ..Default::default()
            }),
            cx,
        )
    });
    v.run_until_parked();
    v.simulate_keystrokes("cmd-a tab");
    assert_eq!(state(&o, &v).0, "\ta\n\tb");
}
#[gpui::test]
fn outdent_removes_a_partial_unit_of_spaces(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"  abc");
    v.simulate_keystrokes("shift-tab");
    assert_eq!(state(&o, &v).0, "abc");
}
#[gpui::test]
fn blank_lines_are_not_indented(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"a\n\n  \nb");
    v.simulate_keystrokes("cmd-a tab");
    assert_eq!(state(&o, &v).0, "    a\n\n  \n    b");
}
#[gpui::test]
fn indent_at_two_carets_on_one_line_inserts_twice(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc");
    carets(&o, &mut v, &[2, 0]);
    v.simulate_keystrokes("tab");
    assert_eq!(state(&o, &v).0, "    ab    c");
    o.read_with(&v, |s, _| {
        assert_eq!(
            s.documents.active().unwrap().selections.selections,
            vec![Selection::caret(10), Selection::caret(4)]
        )
    });
}
#[gpui::test]
fn indent_on_a_caret_and_a_multi_line_selection_treats_each_by_its_own_rule(
    cx: &mut TestAppContext,
) {
    let (_t, o, mut v) = setup(cx, b"abc\ndef\nghi");
    selections(
        &o,
        &mut v,
        &[
            Selection {
                anchor: 5,
                head: 10,
            },
            Selection::caret(1),
        ],
    );
    v.simulate_keystrokes("tab");
    assert_eq!(state(&o, &v).0, "a    bc\n    def\n    ghi");
}

fn camel_humps(owner: &Entity<Foundation>, v: &mut VisualTestContext, enabled: bool) {
    owner.update(v, |s, cx| {
        let source = format!(r#"{{"editor.camelHumps":{enabled}}}"#);
        s.apply_settings(crate::state::settings::load(&s.settings, Some(&source)), cx);
    });
    v.run_until_parked();
}
#[gpui::test]
fn alt_right_with_camel_humps_on_stops_inside_the_name(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"getElementById");
    camel_humps(&o, &mut v, true);
    v.simulate_keystrokes("alt-right");
    assert_eq!(state(&o, &v).1.head, 3);
    v.simulate_keystrokes("alt-shift-right");
    assert_eq!(
        state(&o, &v).1,
        Selection {
            anchor: 3,
            head: 10
        }
    );
    v.simulate_keystrokes("alt-left");
    assert_eq!(state(&o, &v).1, Selection::caret(3));
    carets(&o, &mut v, &[10]);
    v.simulate_keystrokes("alt-backspace");
    assert_eq!(state(&o, &v).0, "getById");
}
#[gpui::test]
fn double_click_with_camel_humps_on_selects_one_hump(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"getElementById");
    camel_humps(&o, &mut v, true);
    let position = v.update(|w, cx| {
        o.read_with(cx, |s, _| {
            let bounds = s.input.bounds.unwrap().1;
            let rect = s.input_range_bounds(5..5, bounds, w, cx).unwrap();
            gpui::point(rect.left(), rect.center().y)
        })
    });
    v.simulate_event(gpui::MouseDownEvent {
        position,
        button: gpui::MouseButton::Left,
        modifiers: Default::default(),
        click_count: 2,
        first_mouse: false,
    });
    v.simulate_mouse_up(position, gpui::MouseButton::Left, Default::default());
    assert_eq!(
        state(&o, &v).1,
        Selection {
            anchor: 3,
            head: 10
        }
    );
}
#[gpui::test]
fn camel_humps_setting_applies_on_reload_without_restart(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"getElementById");
    v.simulate_keystrokes("alt-right");
    assert_eq!(state(&o, &v).1.head, 14);
    carets(&o, &mut v, &[0]);
    camel_humps(&o, &mut v, true);
    v.simulate_keystrokes("alt-right");
    assert_eq!(state(&o, &v).1.head, 3);
    carets(&o, &mut v, &[0]);
    camel_humps(&o, &mut v, false);
    v.simulate_keystrokes("alt-right");
    assert_eq!(state(&o, &v).1.head, 14);
}
#[gpui::test]
fn read_only_document_rejects_every_line_and_comment_command(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"a {\nb\n}");
    carets(&o, &mut v, &[1, 4]);
    o.update(&mut v, |s, cx| {
        s.documents.get_mut(1).unwrap().read_only_reason = Some("read only".into());
        cx.notify();
    });
    v.run_until_parked();
    put(&mut v, "p\nq");
    v.simulate_keystrokes(
        "alt-up alt-down shift-alt-down shift-cmd-k cmd-enter shift-cmd-enter \
         alt-cmd-enter cmd-/ alt-shift-a ctrl-alt-i tab shift-tab cmd-v cmd-x",
    );
    v.simulate_input("(");
    assert_eq!(state(&o, &v).0, "a {\nb\n}");
    o.read_with(&v, |s, _| {
        let doc = s.documents.active().unwrap();
        assert_eq!(doc.version, 0);
        assert_eq!(doc.selections.selections.len(), 2);
    });
}
#[gpui::test]
fn per_caret_paste_with_crlf_text_maps_one_line_per_caret(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"a\nb\nc");
    carets(&o, &mut v, &[1, 3, 5]);
    put(&mut v, "1\r\n2\r\n3\r\n");
    v.simulate_keystrokes("cmd-v");
    assert_eq!(state(&o, &v).0, "a1\nb2\nc3");
}
#[gpui::test]
fn cut_of_the_last_line_without_a_final_newline_undoes_exactly(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"a\nb");
    carets(&o, &mut v, &[3]);
    v.simulate_keystrokes("cmd-x");
    assert_eq!(clipboard(&mut v), "b\n");
    assert_eq!(state(&o, &v).0, "a");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&o, &v), ("a\nb".into(), Selection::caret(3)));
}
#[gpui::test]
fn copy_reference_in_a_crlf_file_counts_lines_from_one(cx: &mut TestAppContext) {
    let (t, o, mut v) = setup(cx, b"a\r\nb\r\nc");
    o.update(&mut v, |s, _| {
        s.project_root = Some(t.path().canonicalize().unwrap())
    });
    carets(&o, &mut v, &[4]);
    v.simulate_keystrokes("alt-shift-cmd-c");
    assert_eq!(clipboard(&mut v), "a.ts:3");
}

#[gpui::test]
fn line_wise_cut_removes_the_last_line_separator_once_across_carets(cx: &mut TestAppContext) {
    for (source, heads, expected, copied) in [
        ("a\nb\nc", vec![4, 2], "a", "b\nc\n"),
        ("a\nb\nc", vec![4, 0], "b", "a\nc\n"),
        ("a\nb\nc", vec![4, 0, 2], "", "a\nb\nc\n"),
        ("a\r\nb", vec![3], "a", "b\n"),
        ("b", vec![1], "", "b\n"),
    ] {
        let (_t, o, mut v) = setup(cx, source.as_bytes());
        carets(&o, &mut v, &heads);
        let before = o.read_with(&v, |s, _| s.documents.active().unwrap().selections.clone());
        v.simulate_keystrokes("cmd-x");
        assert_eq!(clipboard(&mut v), copied, "{source:?} {heads:?}");
        assert_eq!(state(&o, &v).0, expected, "{source:?} {heads:?}");
        v.simulate_keystrokes("cmd-z");
        assert_eq!(state(&o, &v).0, source);
        o.read_with(&v, |s, _| {
            assert_eq!(s.documents.active().unwrap().selections, before)
        });
    }
}

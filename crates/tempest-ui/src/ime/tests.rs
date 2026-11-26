use crate::input::tests::{setup, state};
use gpui::{EntityInputHandler, TestAppContext};

#[gpui::test]
fn native_multi_character_reconstruction_undoes_the_whole_word(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"");
    // Recorded native operations: the input method removes and rebuilds a suffix.
    v.simulate_keystrokes("t i e backspace");
    v.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_text_in_range(None, "ê", window, cx)
        })
    });
    v.simulate_keystrokes("n backspace backspace");
    v.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_text_in_range(None, "ến", window, cx)
        })
    });
    v.simulate_keystrokes("g space");
    assert_eq!(state(&owner, &v).0, "tiếng ");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&owner, &v).0, "");
    v.simulate_keystrokes("cmd-shift-z");
    assert_eq!(state(&owner, &v).0, "tiếng ");
}

#[gpui::test]
fn ime_replacement_range_converts_after_astral_characters(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, "😀ab".as_bytes());
    v.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(Some(2..3), "tiếng", Some(5..5), window, cx);
            assert_eq!(view.marked_text_range(window, cx), Some(2..7));
            assert_eq!(
                view.selected_text_range(false, window, cx).unwrap().range,
                7..7
            );
            let mut adjusted = None;
            assert_eq!(
                view.text_for_range(0..8, &mut adjusted, window, cx)
                    .unwrap(),
                "😀tiếngb"
            );
            assert_eq!(adjusted, Some(0..8));
            let doc = view.documents.active().unwrap();
            assert!(!doc.dirty && doc.version == 0 && !doc.history.can_undo());
            assert_eq!(doc.syntax_snapshot().unwrap().serialize(), "😀ab");
            assert_eq!(doc.server_snapshot().unwrap().serialize(), "😀ab");
        })
    });
    v.run_until_parked();
    v.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, "tiế", Some(1..3), window, cx);
            assert_eq!(
                view.selected_text_range(false, window, cx).unwrap().range,
                3..5
            );
            assert_eq!(view.marked_text_range(window, cx), Some(2..5));
            view.replace_text_in_range(None, "tiếng", window, cx);
            assert!(view.marked_text_range(window, cx).is_none());
            assert_eq!(view.documents.active().unwrap().version, 1);
        })
    });
    assert_eq!(state(&owner, &v).0, "😀tiếngb");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&owner, &v).0, "😀ab");
    v.simulate_keystrokes("cmd-shift-z");
    assert_eq!(state(&owner, &v).0, "😀tiếngb");
}
#[gpui::test]
fn composition_preview_paints_underline_and_answers_candidate_bounds(cx: &mut TestAppContext) {
    use crate::{
        state::theme::Appearance,
        theme_adapter::{ThemeAdapter, color},
    };
    let (_temp, owner, mut v) = setup(cx, format!("😀{}", "a".repeat(2000)).as_bytes());
    for appearance in [Appearance::Dark, Appearance::Light] {
        v.update(|window, app| {
            app.set_global(ThemeAdapter::new(appearance));
            owner.update(app, |view, cx| {
                view.replace_and_mark_text_in_range(Some(1002..1003), "ế", Some(1..1), window, cx)
            });
        });
        v.run_until_parked();
        v.update(|window, app| {
            owner.update(app, |view, cx| {
                assert!(view.documents.active().unwrap().viewport.borrow().x > 0.);
                let bounds = view.input.bounds.unwrap().1;
                let rect = view.bounds_for_range(1002..1003, bounds, window, cx).unwrap();
                let caret = view.bounds_for_range(1003..1003, bounds, window, cx).unwrap();
                assert_eq!(caret.origin.x, rect.origin.x + rect.size.width);
                let point = gpui::point(caret.origin.x, caret.origin.y + caret.size.height / 2.);
                assert_eq!(view.character_index_for_point(point, window, cx), Some(1003));
                let a = cx.global::<ThemeAdapter>();
                let line = gpui::Bounds::new(
                    gpui::point(rect.origin.x, rect.origin.y+rect.size.height-crate::theme_adapter::length(a.scales.border.hairline)),
                    gpui::size(rect.size.width,crate::theme_adapter::length(a.scales.border.hairline)),
                );
                let expected = window.pixel_snap_bounds(line).scale(window.scale_factor());
                assert!(window.painted_quads().iter().any(|q| q.background == color(a.theme.color.text_primary).into() && q.bounds==expected),
                    "marked underline must match the candidate glyph span and one-pixel token: {expected:?}");
                view.clear_composition();
                cx.notify();
            })
        });
    }
}
#[gpui::test]
fn composition_unmark_commits_once_and_read_only_rejects_every_input_path(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"original");
    v.simulate_keystrokes("cmd-a");
    v.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, "hello", None, window, cx);
            view.replace_and_mark_text_in_range(Some(1..4), "ế", Some(1..1), window, cx);
            assert_eq!(view.visible_snapshot().unwrap().0.serialize(), "hếo");
            assert_eq!(
                view.documents
                    .active()
                    .unwrap()
                    .buffer
                    .as_ref()
                    .unwrap()
                    .serialize(),
                "original"
            );
            view.unmark_text(window, cx);
            assert_eq!(view.documents.active().unwrap().version, 1);
        })
    });
    assert_eq!(state(&owner, &v).0, "hếo");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&owner, &v).0, "original");
    v.update(|window, app| {
        owner.update(app, |view, cx| {
            view.documents.get_mut(1).unwrap().read_only_reason = Some("Definition target".into());
            view.replace_and_mark_text_in_range(None, "no", None, window, cx);
            assert!(
                view.composition().is_none(),
                "read-only composition must not appear even provisionally"
            );
            view.replace_text_in_range(Some(0..8), "no", window, cx);
            view.unmark_text(window, cx);
            assert!(view.composition().is_none());
        })
    });
    assert_eq!(state(&owner, &v).0, "original");
}

#[gpui::test]
fn undo_cancels_provisional_text_and_close_commits_before_asking(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"");
    v.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, "ế", None, window, cx)
        })
    });
    v.run_until_parked();
    v.simulate_keystrokes("cmd-z");
    owner.read_with(&v, |view, _| assert!(view.composition().is_none()));
    assert_eq!(state(&owner, &v).0, "");
    v.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, "ế", None, window, cx)
        })
    });
    v.run_until_parked();
    v.simulate_keystrokes("cmd-w");
    owner.read_with(&v, |view, _| {
        assert!(view.dialog.is_some());
        assert!(view.composition().is_none());
        assert_eq!(view.documents.active().unwrap().version, 1);
    });
    v.simulate_keystrokes("escape cmd-z");
    assert_eq!(state(&owner, &v).0, "");
}

#[gpui::test]
fn native_commit_is_isolated_from_adjacent_typing(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"");
    v.simulate_keystrokes("x");
    v.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, "ế", None, window, cx);
            view.unmark_text(window, cx);
        })
    });
    v.simulate_keystrokes("y cmd-z");
    assert_eq!(state(&owner, &v).0, "xế");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&owner, &v).0, "x");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&owner, &v).0, "");
}

fn open_line_input(
    owner: &gpui::Entity<crate::foundation::Foundation>,
    v: &mut gpui::VisualTestContext,
) {
    v.update(|window, app| owner.update(app, |view, cx| view.open_line_input(window, cx)));
    v.run_until_parked();
}
fn query(
    owner: &gpui::Entity<crate::foundation::Foundation>,
    v: &gpui::VisualTestContext,
) -> String {
    owner.read_with(v, |view, _| view.line_input.as_ref().unwrap().text())
}

#[gpui::test]
fn typing_reaches_an_open_line_input_with_no_tab_open(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"");
    owner.update(&mut v, |view, _| {
        view.documents.tabs.clear();
        view.documents.active = None;
    });
    open_line_input(&owner, &mut v);
    v.simulate_input("hello");
    assert_eq!(query(&owner, &v), "hello");
    v.update(|_, app| app.write_to_clipboard(gpui::ClipboardItem::new_string("a\r\nb\nc".into())));
    v.simulate_keystrokes("cmd-a cmd-v");
    assert_eq!(query(&owner, &v), "a b c");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(query(&owner, &v), "hello");
    v.simulate_keystrokes("cmd-shift-z");
    assert_eq!(query(&owner, &v), "a b c");
}

#[gpui::test]
fn typing_reaches_an_open_line_input_over_a_read_only_document(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"original");
    owner.update(&mut v, |view, _| {
        view.documents.get_mut(1).unwrap().read_only_reason = Some("Definition target".into());
    });
    open_line_input(&owner, &mut v);
    v.simulate_input("query");
    v.update(|_, app| app.write_to_clipboard(gpui::ClipboardItem::new_string("pasted".into())));
    v.simulate_keystrokes("cmd-a cmd-v");
    assert_eq!(query(&owner, &v), "pasted");
    assert_eq!(state(&owner, &v).0, "original");
}

#[gpui::test]
fn printable_key_reaches_the_line_input_exactly_once(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"");
    open_line_input(&owner, &mut v);
    v.simulate_keystrokes("a");
    assert_eq!(query(&owner, &v), "a");
}

#[gpui::test]
fn line_input_backspace_reconstruction_yields_tiếng(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"");
    open_line_input(&owner, &mut v);
    v.simulate_keystrokes("t i e backspace");
    v.simulate_input("ê");
    v.simulate_keystrokes("n backspace backspace");
    v.simulate_input("ến");
    v.simulate_keystrokes("g space");
    assert_eq!(query(&owner, &v), "tiếng ");
    v.simulate_keystrokes("home");
    owner.read_with(&v, |view, _| {
        assert_eq!(
            view.line_input.as_ref().unwrap().selections,
            tempest_text::SelectionSet::caret(0)
        );
    });
    v.simulate_keystrokes("right shift-right");
    owner.read_with(&v, |view, _| {
        assert_eq!(
            view.line_input.as_ref().unwrap().selections.selections[0],
            tempest_text::Selection { anchor: 1, head: 2 }
        );
    });
    v.simulate_keystrokes("delete");
    assert_eq!(query(&owner, &v), "tếng ");
    v.simulate_keystrokes("end");
    owner.read_with(&v, |view, _| {
        let input = view.line_input.as_ref().unwrap();
        assert_eq!(
            input.selections,
            tempest_text::SelectionSet::caret(input.buffer.len_bytes())
        );
    });
    v.simulate_keystrokes("alt-backspace");
    assert_eq!(query(&owner, &v), "");
    v.simulate_keystrokes("cmd-backspace");
    assert_eq!(query(&owner, &v), "");
}

#[gpui::test]
fn line_input_marks_then_commits_tiếng(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"original");
    open_line_input(&owner, &mut v);
    v.simulate_input("x");
    assert_eq!(query(&owner, &v), "x");
    v.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(Some(0..1), "tiếng", Some(1..3), window, cx);
            assert_eq!(view.marked_text_range(window, cx), Some(0..5));
            assert_eq!(
                view.selected_text_range(false, window, cx).unwrap().range,
                1..3
            );
            let mut adjusted = None;
            assert_eq!(
                view.text_for_range(0..5, &mut adjusted, window, cx)
                    .as_deref(),
                Some("tiếng")
            );
            assert_eq!(adjusted, Some(0..5));
            assert_eq!(view.text_length_utf16(window, cx), Some(5));
            assert_eq!(view.text_input_editable_range(window, cx), Some(0..5));
            assert_eq!(view.line_input.as_ref().unwrap().buffer.serialize(), "x");
            let bounds = view.input.line_bounds.unwrap();
            let rect = view.bounds_for_range(0..1, bounds, window, cx).unwrap();
            assert!(rect.size.width > gpui::Pixels::ZERO);
            assert_eq!(
                view.character_index_for_point(rect.origin, window, cx),
                Some(0)
            );
        })
    });
    v.simulate_input("tiếng");
    assert_eq!(query(&owner, &v), "tiếng");
    v.update(|window, app| {
        owner.update(app, |view, cx| {
            assert!(view.marked_text_range(window, cx).is_none());
            assert_eq!(
                view.selected_text_range(false, window, cx).unwrap().range,
                5..5
            );
        })
    });
    assert_eq!(state(&owner, &v).0, "original");
}

#[gpui::test]
fn line_input_typing_never_touches_the_document(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"original");
    let snapshot = |view: &crate::foundation::Foundation| {
        let doc = view.documents.active().unwrap();
        (
            doc.version,
            doc.dirty,
            doc.history.version(),
            doc.history.can_undo(),
            doc.history.can_redo(),
            doc.selections.clone(),
            doc.server_snapshot().unwrap().serialize(),
            doc.syntax_snapshot().unwrap().serialize(),
            doc.lsp_edits.as_ref().map(Vec::len),
        )
    };
    let before = owner.read_with(&v, |view, _| snapshot(view));
    open_line_input(&owner, &mut v);
    v.simulate_input("hello");
    v.simulate_keystrokes("backspace left delete cmd-a cmd-x cmd-z cmd-shift-z");
    v.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, "tiếng", None, window, cx);
            assert_eq!(snapshot(view), before);
            view.unmark_text(window, cx);
        })
    });
    assert_eq!(owner.read_with(&v, |view, _| snapshot(view)), before);
}

#[gpui::test]
fn closing_the_line_input_returns_typing_to_the_editor(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"");
    open_line_input(&owner, &mut v);
    v.simulate_input("query");
    owner.update(&mut v, |view, cx| view.close_line_input(cx));
    v.run_until_parked();
    v.simulate_input("editor");
    assert_eq!(state(&owner, &v).0, "editor");
}

fn set_many(
    owner: &gpui::Entity<crate::foundation::Foundation>,
    v: &mut gpui::VisualTestContext,
    heads: &[usize],
) {
    let selections: Vec<_> = heads
        .iter()
        .copied()
        .map(tempest_text::Selection::caret)
        .collect();
    crate::caret_tests::set_selections(owner, v, &selections);
}
fn prove_input(
    owner: &gpui::Entity<crate::foundation::Foundation>,
    v: &mut gpui::VisualTestContext,
    original: &str,
) {
    v.simulate_input("x");
    assert!(state(owner, v).0.starts_with('x'));
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(owner, v).0, original);
}
#[gpui::test]
fn committed_text_is_inserted_at_every_caret(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"a b c");
    set_many(&o, &mut v, &[3, 1, 5]);
    v.simulate_input("ế");
    assert_eq!(state(&o, &v).0, "aế bế cế");
    assert_eq!(state(&o, &v).1.head, 9);
}
#[gpui::test]
fn backspace_reconstruction_yields_tiếng_at_every_caret(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"\n\n");
    set_many(&o, &mut v, &[2, 0, 1]);
    v.simulate_keystrokes("t i e backspace");
    v.simulate_input("ê");
    v.simulate_keystrokes("n backspace backspace");
    v.simulate_keystrokes("e->ến");
    v.simulate_keystrokes("g space");
    assert_eq!(state(&o, &v).0, "tiếng \ntiếng \ntiếng ");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&o, &v).0, "\n\n");
}
#[gpui::test]
fn marked_text_previews_at_the_primary_caret_only(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa aa");
    prove_input(&o, &mut v, "aa aa aa");
    set_many(&o, &mut v, &[5, 2, 8]);
    v.update(|w, app| {
        o.update(app, |s, cx| {
            s.replace_and_mark_text_in_range(None, "tiếng", None, w, cx);
            let (buffer, selections) = s.visible_snapshot().unwrap();
            assert_eq!(buffer.serialize(), "aa aatiếng aa");
            assert_eq!(s.marked_text_range(w, cx), Some(5..10));
            assert_eq!(
                selections.selections,
                vec![
                    tempest_text::Selection::caret(12),
                    tempest_text::Selection::caret(2),
                    tempest_text::Selection::caret(15)
                ]
            );
            assert_eq!(s.documents.active().unwrap().version, 2);
        })
    });
}
#[gpui::test]
fn marked_text_preview_keeps_secondary_selections_in_place(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa aa");
    prove_input(&o, &mut v, "aa aa aa");
    crate::caret_tests::set_selections(
        &o,
        &mut v,
        &[
            tempest_text::Selection { anchor: 3, head: 5 },
            tempest_text::Selection { anchor: 0, head: 2 },
            tempest_text::Selection { anchor: 8, head: 6 },
        ],
    );
    v.update(|w, app| {
        o.update(app, |s, cx| {
            s.replace_and_mark_text_in_range(None, "tiếng", None, w, cx);
            let (buffer, selections) = s.visible_snapshot().unwrap();
            assert_eq!(buffer.serialize(), "aa tiếng aa");
            assert_eq!(s.marked_text_range(w, cx), Some(3..8));
            assert_eq!(
                selections.selections,
                vec![
                    tempest_text::Selection::caret(10),
                    tempest_text::Selection { anchor: 0, head: 2 },
                    tempest_text::Selection {
                        anchor: 13,
                        head: 11
                    }
                ]
            );
        })
    });
}
#[gpui::test]
fn committing_marked_text_inserts_it_at_every_caret_in_one_undo_step(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa aa");
    prove_input(&o, &mut v, "aa aa aa");
    set_many(&o, &mut v, &[5, 2, 8]);
    v.update(|w, app| {
        o.update(app, |s, cx| {
            s.replace_and_mark_text_in_range(None, "tiế", None, w, cx)
        })
    });
    // One native commit carries the whole word through the registered handler.
    v.simulate_keystrokes("t->tiếng");
    assert_eq!(state(&o, &v).0, "aatiếng aatiếng aatiếng");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&o, &v).0, "aa aa aa");
    o.read_with(&v, |s, _| {
        assert_eq!(
            s.documents.active().unwrap().selections.selections,
            vec![
                tempest_text::Selection::caret(5),
                tempest_text::Selection::caret(2),
                tempest_text::Selection::caret(8)
            ]
        )
    });
}
#[gpui::test]
fn commit_of_a_composition_that_replaced_text_rewrites_the_same_letters_at_every_caret(
    cx: &mut TestAppContext,
) {
    let (_t, o, mut v) = setup(cx, b"tieng tieng tieng");
    prove_input(&o, &mut v, "tieng tieng tieng");
    set_many(&o, &mut v, &[11, 5, 17]);
    v.update(|w, app| {
        o.update(app, |s, cx| {
            s.replace_and_mark_text_in_range(Some(6..11), "tiế", None, w, cx)
        })
    });
    // One native commit carries the whole word through the registered handler.
    v.simulate_keystrokes("t->tiếng");
    assert_eq!(state(&o, &v).0, "tiếng tiếng tiếng");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&o, &v).0, "tieng tieng tieng");
}
#[gpui::test]
fn mirrored_replacement_range_rewrites_the_same_letters_at_every_caret(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, "😀tieng 😀tieng 😀tieng".as_bytes());
    prove_input(&o, &mut v, "😀tieng 😀tieng 😀tieng");
    set_many(&o, &mut v, &[19, 9, 29]);
    v.update(|w, app| {
        o.update(app, |s, cx| {
            s.replace_text_in_range(Some(10..15), "tiếng", w, cx)
        })
    });
    assert_eq!(state(&o, &v).0, "😀tiếng 😀tiếng 😀tiếng");
}
#[gpui::test]
fn caret_with_an_invalid_mirrored_range_is_left_unchanged(cx: &mut TestAppContext) {
    // Underflow, overflow, a grapheme split, a line break and overlapping neighbours.
    for (text, heads, range, expected) in [
        ("a tieng", vec![7, 1], 2..7, "a tiếng"),
        ("abc x", vec![1, 5], 0..3, "tiếng x"),
        ("ab e\u{301}", vec![2, 6], 1..2, "atiếng e\u{301}"),
        ("abc\nx", vec![3, 5], 1..3, "atiếng\nx"),
        ("ab 😀", vec![2, 7], 1..2, "atiếng 😀"),
        ("abcdef", vec![4, 3], 1..4, "atiếngef"),
    ] {
        let (_t, o, mut v) = setup(cx, text.as_bytes());
        prove_input(&o, &mut v, text);
        set_many(&o, &mut v, &heads);
        v.update(|w, app| {
            o.update(app, |s, cx| {
                s.replace_text_in_range(Some(range.clone()), "tiếng", w, cx)
            })
        });
        assert_eq!(state(&o, &v).0, expected, "{text:?} {range:?}");
    }
}
#[gpui::test]
fn input_handler_selection_change_collapses_to_one_selection(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa aa");
    prove_input(&o, &mut v, "aa aa aa");
    set_many(&o, &mut v, &[5, 2, 8]);
    v.update(|w, app| o.update(app, |s, cx| s.set_selected_text_range(1..4, w, cx)));
    o.read_with(&v, |s, _| {
        assert_eq!(
            s.documents.active().unwrap().selections.selections,
            vec![tempest_text::Selection { anchor: 1, head: 4 }]
        )
    });
}
#[gpui::test]
fn undo_during_composition_cancels_it_and_keeps_all_carets(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa aa");
    prove_input(&o, &mut v, "aa aa aa");
    set_many(&o, &mut v, &[5, 2, 8]);
    v.update(|w, app| {
        o.update(app, |s, cx| {
            s.replace_and_mark_text_in_range(None, "tiếng", None, w, cx)
        })
    });
    v.run_until_parked();
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&o, &v).0, "aa aa aa");
    o.read_with(&v, |s, _| {
        assert!(s.composition().is_none());
        assert_eq!(
            s.documents.active().unwrap().selections.selections,
            vec![
                tempest_text::Selection::caret(5),
                tempest_text::Selection::caret(2),
                tempest_text::Selection::caret(8)
            ]
        );
    });
}

#[gpui::test]
fn composition_over_a_selection_replaces_each_secondary_selection(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"a bbbb cc");
    prove_input(&o, &mut v, "a bbbb cc");
    crate::caret_tests::set_selections(
        &o,
        &mut v,
        &[
            tempest_text::Selection { anchor: 2, head: 6 },
            tempest_text::Selection { anchor: 0, head: 1 },
            tempest_text::Selection { anchor: 9, head: 7 },
        ],
    );
    v.update(|w, app| {
        o.update(app, |s, cx| {
            s.replace_and_mark_text_in_range(Some(2..6), "tiếng", None, w, cx);
            s.unmark_text(w, cx);
        })
    });
    assert_eq!(state(&o, &v).0, "tiếng tiếng tiếng");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&o, &v).0, "a bbbb cc");
}
#[gpui::test]
fn direct_range_matching_the_primary_selection_is_mirrored(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"tieng tieng tieng");
    prove_input(&o, &mut v, "tieng tieng tieng");
    crate::caret_tests::set_selections(
        &o,
        &mut v,
        &[
            tempest_text::Selection {
                anchor: 6,
                head: 11,
            },
            tempest_text::Selection { anchor: 3, head: 5 },
            tempest_text::Selection {
                anchor: 15,
                head: 17,
            },
        ],
    );
    v.update(|w, app| {
        o.update(app, |s, cx| {
            s.replace_text_in_range(Some(6..11), "tiếng", w, cx)
        })
    });
    assert_eq!(state(&o, &v).0, "tiếng tiếng tiếng");
}

#[gpui::test]
fn composition_remembers_that_it_began_over_the_primary_selection(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aaa bbbb cc");
    prove_input(&o, &mut v, "aaa bbbb cc");
    crate::caret_tests::set_selections(
        &o,
        &mut v,
        &[
            tempest_text::Selection { anchor: 4, head: 8 },
            tempest_text::Selection { anchor: 0, head: 3 },
            tempest_text::Selection {
                anchor: 9,
                head: 11,
            },
        ],
    );
    v.update(|w, app| {
        o.update(app, |s, cx| {
            s.replace_and_mark_text_in_range(None, "x", None, w, cx);
            // This update also replaces the following separator in the primary preview.
            s.replace_and_mark_text_in_range(Some(4..6), "tiếng", None, w, cx);
        })
    });
    v.simulate_keystrokes("t->tiếng");
    assert_eq!(state(&o, &v).0, "tiếngtiếngtiếng");
}

#[gpui::test]
fn composition_mirrors_the_widened_range(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"tieng tieng tieng");
    prove_input(&o, &mut v, "tieng tieng tieng");
    set_many(&o, &mut v, &[11, 5, 17]);
    v.update(|w, app| {
        o.update(app, |s, cx| {
            s.replace_and_mark_text_in_range(Some(6..11), "tiế", None, w, cx);
            s.replace_and_mark_text_in_range(Some(6..10), "tiếng", None, w, cx);
        })
    });
    v.simulate_keystrokes("t->tiếng");
    // The final caret has no following separator, so its mirrored range overflows.
    assert_eq!(state(&o, &v).0, "tiếngtiếngtieng");
}

#[gpui::test]
fn unmark_mirrors_a_mark_update_that_also_replaced_the_separator(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"a a ");
    prove_input(&o, &mut v, "a a ");
    set_many(&o, &mut v, &[1, 3]);
    v.update(|w, app| {
        o.update(app, |s, cx| {
            s.replace_and_mark_text_in_range(Some(0..1), "x", None, w, cx);
            s.replace_and_mark_text_in_range(Some(0..2), "z", None, w, cx);
            s.unmark_text(w, cx);
        })
    });
    assert_eq!(state(&o, &v).0, "zz");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&o, &v).0, "a a ");
}

#[gpui::test]
fn unsafe_widening_still_replaces_owned_secondary_selections(cx: &mut TestAppContext) {
    use tempest_text::Selection;
    for (source, selections, expected) in [
        (
            "a bb\n",
            vec![
                Selection { anchor: 0, head: 1 },
                Selection { anchor: 2, head: 4 },
            ],
            "zz\n",
        ),
        (
            "a b😀",
            vec![
                Selection { anchor: 0, head: 1 },
                Selection { anchor: 2, head: 3 },
            ],
            "zz😀",
        ),
        (
            "a bc",
            vec![
                Selection { anchor: 0, head: 1 },
                Selection { anchor: 2, head: 3 },
                Selection { anchor: 3, head: 4 },
            ],
            "zzz",
        ),
    ] {
        let (_t, o, mut v) = setup(cx, source.as_bytes());
        prove_input(&o, &mut v, source);
        crate::caret_tests::set_selections(&o, &mut v, &selections);
        v.update(|w, app| {
            o.update(app, |s, cx| {
                s.replace_and_mark_text_in_range(None, "x", None, w, cx);
                s.replace_and_mark_text_in_range(Some(0..2), "z", None, w, cx);
                s.unmark_text(w, cx);
            })
        });
        assert_eq!(state(&o, &v).0, expected, "{source:?}");
    }
}

#[gpui::test]
fn caret_started_widening_skips_secondaries_without_a_fitting_mirror(cx: &mut TestAppContext) {
    for (source, carets, expected) in [
        ("ab cd\nx", [5, 7], "ab cdé\nx"),
        ("ab cd\nab cd", [5, 11], "ab cdé\nab cdé"),
        ("ab cd\nx", [5, 0], "ab cdé\nx"),
    ] {
        for unmark in [true, false] {
            let (_t, o, mut v) = setup(cx, source.as_bytes());
            prove_input(&o, &mut v, source);
            set_many(&o, &mut v, &carets);
            v.update(|w, app| {
                o.update(app, |s, cx| {
                    s.replace_and_mark_text_in_range(None, "e", None, w, cx);
                    s.replace_and_mark_text_in_range(Some(3..6), "cdé", None, w, cx);
                    if unmark {
                        s.unmark_text(w, cx);
                    } else {
                        s.replace_text_in_range(None, "cdé", w, cx);
                    }
                })
            });
            assert_eq!(state(&o, &v).0, expected, "{source:?}, unmark={unmark}");
            v.simulate_keystrokes("cmd-z");
            assert_eq!(state(&o, &v).0, source);
        }
    }
}

#[gpui::test]
fn skipped_eof_caret_preserves_an_adjacent_fitting_mirror(cx: &mut TestAppContext) {
    for skipped in [9, 8] {
        for unmark in [true, false] {
            let source = "ab cd\nxyz";
            let (_t, o, mut v) = setup(cx, source.as_bytes());
            prove_input(&o, &mut v, source);
            set_many(&o, &mut v, &[0, 7, skipped]);
            v.update(|w, app| {
                o.update(app, |s, cx| {
                    s.replace_and_mark_text_in_range(None, "e", None, w, cx);
                    s.replace_and_mark_text_in_range(Some(0..3), "é", None, w, cx);
                    if unmark {
                        s.unmark_text(w, cx);
                    } else {
                        s.replace_text_in_range(None, "é", w, cx);
                    }
                })
            });
            eprintln!("EOF probe unmark={unmark}: {:?}", state(&o, &v).0);
            assert_eq!(state(&o, &v).0, "é cd\nxé", "unmark={unmark}");
            v.simulate_keystrokes("cmd-z");
            assert_eq!(state(&o, &v).0, source);
        }
    }
}

#[gpui::test]
fn multiline_line_input_accepts_native_replacement_and_marked_newlines(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"original");
    open_line_input(&owner, &mut v);
    v.update(|window, app| {
        owner.update(app, |view, cx| {
            view.text_target_mut().unwrap().multiline = true;
            view.replace_text_in_range(None, "first\n", window, cx);
            view.replace_and_mark_text_in_range(None, "tiếng\nđây", None, window, cx);
            let input = view.text_target().unwrap();
            assert_eq!(input.buffer.serialize(), "first\n");
            assert_eq!(input.text(), "first\ntiếng\nđây");
            assert_eq!(view.marked_text_range(window, cx), Some(6..15));
            view.unmark_text(window, cx);
            assert_eq!(view.marked_text_range(window, cx), None);
            assert_eq!(
                view.text_target().unwrap().buffer.serialize(),
                "first\ntiếng\nđây"
            );
            // The shared input callbacks are exercised before the single-line view paints.
            view.close_line_input(cx);
        })
    });
    assert_eq!(state(&owner, &v).0, "original");
}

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

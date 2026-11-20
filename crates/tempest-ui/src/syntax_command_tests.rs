use crate::{
    foundation::Foundation,
    input::tests::{setup, state},
    state::{actions::ActionId, syntax::PendingCommand},
};
use gpui::{Entity, EntityInputHandler, TestAppContext, VisualTestContext};
use std::time::Duration;
use tempest_text::Selection;

fn pending(owner: &Entity<Foundation>, v: &mut VisualTestContext) {
    owner.update(v, |s, _| {
        let doc = s
            .documents
            .active
            .and_then(|id| s.documents.get_mut(id))
            .unwrap();
        doc.syntax.pending_command = Some(PendingCommand {
            id: ActionId::DuplicateLine,
            version: doc.version,
            deadline: Duration::MAX,
        });
    });
}
#[gpui::test]
fn an_edit_flushes_the_pending_command_first(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc");
    pending(&o, &mut v);
    v.simulate_keystrokes("backspace");
    assert_eq!(state(&o, &v).0, "abcabc");
}
#[gpui::test]
fn editor_action_flushes_the_pending_command_before_select_all(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc");
    pending(&o, &mut v);
    v.simulate_keystrokes("cmd-a");
    assert_eq!(
        state(&o, &v),
        ("abc\nabc".into(), Selection { anchor: 0, head: 7 })
    );
}
#[gpui::test]
fn select_at_flushes_the_pending_command_before_moving_the_caret(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc");
    pending(&o, &mut v);
    o.update(&mut v, |s, cx| s.select_at(1, false, false, cx));
    assert_eq!(state(&o, &v), ("abc\nabc".into(), Selection::caret(1)));
}
#[gpui::test]
fn alt_select_at_flushes_the_pending_command_before_adding_the_caret(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc");
    pending(&o, &mut v);
    o.update(&mut v, |s, cx| {
        s.alt_select_at(1, cx);
    });
    o.read_with(&v, |s, _| {
        assert_eq!(
            s.documents.active().unwrap().selections.selections,
            vec![Selection::caret(1), Selection::caret(4)]
        )
    });
    assert_eq!(state(&o, &v).0, "abc\nabc");
}
#[gpui::test]
fn replace_text_flushes_the_pending_command_before_committed_input(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc");
    pending(&o, &mut v);
    v.simulate_input("X");
    assert_eq!(state(&o, &v).0, "abc\nXabc");
}
#[gpui::test]
fn marked_text_flushes_the_pending_command_before_preview(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc");
    v.simulate_input("Q");
    assert_eq!(state(&o, &v).0, "Qabc");
    pending(&o, &mut v);
    v.update(|w, app| {
        o.update(app, |s, cx| {
            s.replace_and_mark_text_in_range(None, "X", None, w, cx);
            assert_eq!(s.visible_snapshot().unwrap().0.serialize(), "Qabc\nQXabc");
            assert_eq!(
                s.documents
                    .active()
                    .unwrap()
                    .buffer
                    .as_ref()
                    .unwrap()
                    .serialize(),
                "Qabc\nQabc"
            );
        })
    });
}
#[gpui::test]
fn large_file_has_no_tree(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc");
    o.update(&mut v, |s, cx| {
        let doc = s
            .documents
            .active
            .and_then(|id| s.documents.get_mut(id))
            .unwrap();
        doc.mode = crate::state::file_policy::FileMode::Large {
            size_bytes: 20_000_001,
        };
        doc.syntax = Default::default();
        let id = doc.id;
        s.request_syntax(id, vec![0..3], cx);
        assert!(!s.defer_syntax_command(ActionId::DuplicateLine, cx));
        assert!(s.documents.active().unwrap().syntax.tree(0).is_none());
    });
}

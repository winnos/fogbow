use crate::{
    foundation::Foundation,
    input::tests::{setup, state},
    state::{actions::ActionId, focus::FocusRegion, navigation::Direction},
};
use gpui::{Entity, EntityInputHandler, TestAppContext, VisualTestContext};
use tempest_lsp::{
    diagnostics::Batch,
    lifecycle::{Encoding, ServerId},
};
use tempest_text::{Selection, SelectionSet};

fn receive(
    owner: &Entity<Foundation>,
    v: &mut VisualTestContext,
    rows: &[(usize, usize, usize, usize, u32)],
) {
    owner.update(v, |view, cx| {
        let doc = view.documents.get_mut(view.documents.active.unwrap()).unwrap();
        let batch = Batch {server: ServerId(1), uri: "file:///a.ts".into(), version: None,
            diagnostics: rows.iter().map(|(line, start, end_line, end, severity)| serde_json::from_value(serde_json::json!({
                "range":{"start":{"line":line,"character":start},"end":{"line":end_line,"character":end}},
                "severity":severity,"message":format!("problem on line {line}")
            })).unwrap()).collect()};
        doc.diagnostics.receive(batch, doc.version, doc.version, doc.buffer.as_ref().unwrap(), Encoding::Utf8);
        cx.notify();
    });
    v.run_until_parked();
}

#[gpui::test]
fn next_problem_moves_the_caret_reveals_it_and_shows_its_message(cx: &mut TestAppContext) {
    let text = "abc\n".repeat(200);
    let (_t, owner, mut v) = setup(cx, text.as_bytes());
    receive(&owner, &mut v, &[(150, 0, 150, 1, 1)]);
    v.simulate_keystrokes("f8");
    v.run_until_parked();
    assert_eq!(state(&owner, &v).1.head, 600);
    owner.read_with(&v, |view, _| {
        assert!(
            view.documents
                .active()
                .unwrap()
                .viewport
                .borrow()
                .visible
                .contains(&150)
        );
        assert!(view.diagnostic_hover.caret_anchored());
        assert_eq!(
            view.diagnostic_hover.visible().unwrap().diagnostic.message,
            "problem on line 150"
        );
        assert!(view.hover_request.is_none());
        assert_eq!(
            view.hover_documentation.requested.as_ref(),
            view.diagnostic_hover.word()
        );
    });
    assert!(v.debug_bounds("diagnostic-hover").is_some());
}
#[gpui::test]
fn next_problem_collapses_three_carets(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc\ndef");
    receive(&o, &mut v, &[(1, 0, 1, 1, 1)]);
    o.update(&mut v, |view, _| {
        view.documents.get_mut(1).unwrap().selections = SelectionSet {
            selections: vec![
                Selection::caret(0),
                Selection::caret(1),
                Selection::caret(2),
            ],
        }
    });
    v.simulate_keystrokes("f8");
    o.read_with(&v, |view, _| {
        assert_eq!(
            view.documents.active().unwrap().selections,
            SelectionSet::caret(4)
        )
    });
}
#[gpui::test]
fn next_problem_adds_no_back_forward_entry(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc\ndef");
    receive(&o, &mut v, &[(1, 0, 1, 1, 1)]);
    v.simulate_keystrokes("f8 shift-f8 f8");
    o.read_with(&v, |view, _| {
        assert!(view.history.target(Direction::Back).is_none());
        assert!(view.history.target(Direction::Forward).is_none());
    });
}
#[gpui::test]
fn next_problem_runs_a_pending_syntax_command_first(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc\ndef");
    receive(&o, &mut v, &[(1, 0, 1, 1, 1)]);
    o.update(&mut v, |view, _| {
        view.documents.get_mut(1).unwrap().syntax.pending_command =
            Some(crate::state::syntax::PendingCommand {
                id: ActionId::DuplicateLine.try_into().unwrap(),
                version: 0,
                deadline: std::time::Duration::MAX,
            })
    });
    v.simulate_keystrokes("f8");
    assert_eq!(state(&o, &v), ("abc\nabc\ndef".into(), Selection::caret(8)));
    o.read_with(&v, |view, _| {
        assert!(
            view.documents
                .active()
                .unwrap()
                .syntax
                .pending_command
                .is_none()
        )
    });
}
#[gpui::test]
fn next_problem_during_a_composition_commits_it_first(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc\ndef");
    receive(&o, &mut v, &[(1, 0, 1, 1, 1)]);
    v.simulate_input("Q");
    assert_eq!(state(&o, &v).0, "Qabc\ndef");
    v.update(|w, app| {
        o.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, "ế", None, w, cx)
        })
    });
    assert_eq!(state(&o, &v).0, "Qabc\ndef");
    v.simulate_keystrokes("f8");
    assert_eq!(state(&o, &v), ("Qếabc\ndef".into(), Selection::caret(8)));
    o.read_with(&v, |view, _| assert!(view.composition().is_none()));
}
#[gpui::test]
fn next_problem_from_the_find_field_commits_its_marked_text(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc\ndef");
    receive(&o, &mut v, &[(1, 0, 1, 1, 1)]);
    v.simulate_keystrokes("cmd-f");
    v.simulate_input("Q");
    o.read_with(&v, |view, _| {
        assert_eq!(view.find.as_ref().unwrap().query.text(), "Q")
    });
    v.update(|w, app| {
        o.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, "ế", None, w, cx)
        })
    });
    v.simulate_keystrokes("f8");
    v.run_until_parked();
    assert_eq!(state(&o, &v), ("abc\ndef".into(), Selection::caret(4)));
    o.read_with(&v, |view, _| {
        assert_eq!(view.find.as_ref().unwrap().query.text(), "Qế");
        assert!(view.find.as_ref().unwrap().query.composition().is_none());
        assert!(view.action_context().editor_focused);
    });
}
#[gpui::test]
fn next_problem_hides_tooltips_and_notifies_the_platform_once(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc\ndef");
    receive(&o, &mut v, &[(1, 0, 1, 1, 1)]);
    o.update(&mut v, |view, cx| {
        view.tooltips = crate::tooltip::TooltipHost::new(0.);
        cx.notify();
    });
    v.run_until_parked();
    o.update(&mut v, |view, cx| {
        view.hover_tooltip(Some("toolbar-settings"), cx);
        view.tooltips.tick();
        cx.notify();
    });
    v.run_until_parked();
    assert!(o.read_with(&v, |view, _| view.tooltips.visible()));
    crate::language::SELECTION_NOTIFICATIONS.with(|n| n.set(0));
    o.update(&mut v, |view, cx| assert!(view.next_problem(cx)));
    v.run_until_parked();
    o.read_with(&v, |view, _| {
        assert!(!view.tooltips.visible());
        assert!(view.signature.showing.is_none());
    });
    assert_eq!(
        crate::language::SELECTION_NOTIFICATIONS.with(|n| n.get()),
        1
    );
}
#[gpui::test]
fn next_problem_from_the_project_tree_focuses_the_editor(cx: &mut TestAppContext) {
    let (t, o, mut v) = setup(cx, b"abc\ndef");
    receive(&o, &mut v, &[(1, 0, 1, 1, 1)]);
    v.update(|w, app| {
        o.update(app, |view, cx| {
            view.open_project(t.path().to_path_buf(), cx);
            view.focus_region(FocusRegion::Tree, w, cx);
        })
    });
    v.simulate_keystrokes("f8");
    v.run_until_parked();
    assert_eq!(state(&o, &v).1.head, 4);
    o.read_with(&v, |view, _| assert!(view.action_context().editor_focused));
}
#[gpui::test]
fn both_actions_are_disabled_without_problems(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc");
    o.update(&mut v, |view, cx| {
        for id in [ActionId::NextProblem, ActionId::PreviousProblem] {
            assert!(!id.spec().enabled(&view.action_context(), true));
        }
        assert!(!view.next_problem(cx));
        assert!(!view.previous_problem(cx));
    });
    v.simulate_keystrokes("f8 shift-f8");
    assert_eq!(state(&o, &v).1.head, 0);
}
#[gpui::test]
fn next_problem_works_in_a_read_only_document(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc\ndef");
    receive(&o, &mut v, &[(1, 0, 1, 1, 1)]);
    o.update(&mut v, |view, _| {
        view.documents.get_mut(1).unwrap().read_only_reason = Some("dependency".into())
    });
    v.simulate_keystrokes("f8");
    assert_eq!(state(&o, &v), ("abc\ndef".into(), Selection::caret(4)));
}
#[gpui::test]
fn the_jump_lands_on_a_grapheme_boundary(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, "a👩‍💻e\u{301}z".as_bytes());
    receive(&o, &mut v, &[(0, 5, 0, 8, 1)]);
    v.simulate_keystrokes("f8");
    assert_eq!(state(&o, &v).1.head, 1);
}
#[gpui::test]
fn f8_and_shift_f8_are_bound(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc\ndef\nghi");
    receive(&o, &mut v, &[(1, 0, 1, 1, 1), (2, 0, 2, 1, 1)]);
    v.simulate_keystrokes("f8 f8");
    assert_eq!(state(&o, &v).1.head, 8);
    v.simulate_keystrokes("shift-f8");
    assert_eq!(state(&o, &v).1.head, 4);
    assert_eq!(
        ActionId::NextProblem
            .spec()
            .shortcut
            .as_ref()
            .unwrap()
            .text(),
        "F8"
    );
    assert_eq!(
        ActionId::PreviousProblem
            .spec()
            .shortcut
            .as_ref()
            .unwrap()
            .text(),
        "⇧F8"
    );
}

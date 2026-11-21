use crate::{
    foundation::Foundation,
    input::tests::{setup, state},
    state::{actions::ActionId, find::Field},
};
use gpui::{Action, Entity, EntityInputHandler, Modifiers, TestAppContext, VisualTestContext};
use tempest_text::{Selection, SelectionSet};

fn open(v: &mut VisualTestContext) {
    v.simulate_keystrokes("alt-cmd-f");
    v.run_until_parked();
}
fn text(v: &mut VisualTestContext, text: &str) {
    v.simulate_keystrokes("cmd-a");
    if text.is_empty() {
        v.simulate_keystrokes("backspace");
    } else {
        v.simulate_input(text);
    }
    v.run_until_parked();
}
fn replacement(v: &mut VisualTestContext, value: &str) {
    v.simulate_keystrokes("tab");
    text(v, value);
}
fn selections(o: &Entity<Foundation>, v: &VisualTestContext) -> SelectionSet {
    o.read_with(v, |s, _| s.documents.active().unwrap().selections.clone())
}
fn select(o: &Entity<Foundation>, v: &mut VisualTestContext, ranges: &[(usize, usize)]) {
    o.update(v, |s, cx| {
        s.documents
            .active
            .and_then(|id| s.documents.get_mut(id))
            .unwrap()
            .selections = SelectionSet {
            selections: ranges
                .iter()
                .map(|&(anchor, head)| Selection { anchor, head })
                .collect(),
        };
        cx.notify();
    });
}
fn read_only(o: &Entity<Foundation>, v: &mut VisualTestContext) {
    o.update(v, |s, cx| {
        s.documents
            .active
            .and_then(|id| s.documents.get_mut(id))
            .unwrap()
            .read_only_reason = Some("locked".into());
        cx.notify();
    });
    v.run_until_parked();
}
fn counter(o: &Entity<Foundation>, v: &VisualTestContext) -> String {
    o.read_with(v, |s, _| s.find.as_ref().unwrap().counter.text())
}
fn undo_document(o: &Entity<Foundation>, v: &mut VisualTestContext) {
    v.update(|w, app| o.update(app, |s, cx| s.focus_editor(w, cx)));
    v.run_until_parked();
    v.simulate_keystrokes("cmd-z");
}
fn pending(o: &Entity<Foundation>, v: &mut VisualTestContext) -> crate::state::syntax::SyntaxJob {
    o.update(v, |s, cx| {
        let doc = s
            .documents
            .active
            .and_then(|id| s.documents.get_mut(id))
            .unwrap();
        doc.syntax = Default::default();
        let held = doc
            .syntax
            .request(
                tempest_syntax::language_for_path(&doc.path).unwrap(),
                doc.buffer.as_ref().unwrap().snapshot(),
                doc.version,
                vec![0..0],
            )
            .unwrap();
        assert!(s.defer_syntax_command(ActionId::ToggleComment, cx));
        held
    })
}
fn hold(
    o: &Entity<Foundation>,
    v: &mut VisualTestContext,
) -> futures::channel::oneshot::Sender<()> {
    let (tx, rx) = futures::channel::oneshot::channel();
    o.update(v, |s, _| s.find_gate = Some((rx, Default::default())));
    tx
}

#[gpui::test]
fn alt_cmd_f_opens_the_replace_row(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa");
    open(&mut v);
    assert!(v.debug_bounds("replace-row").is_some());
    o.read_with(&v, |s, _| {
        assert!(s.find_focused() && s.replace_open());
        assert_eq!(s.find.as_ref().unwrap().focused, Field::Find);
        assert_eq!(s.find.as_ref().unwrap().query.text(), "aa");
    });
}
#[gpui::test]
fn alt_cmd_f_on_a_read_only_document_opens_the_bar_without_the_replace_row(
    cx: &mut TestAppContext,
) {
    let (_t, o, mut v) = setup(cx, b"aa");
    read_only(&o, &mut v);
    open(&mut v);
    o.read_with(&v, |s, _| {
        assert!(s.find_open() && !s.replace_open() && s.find_focused())
    });
    assert!(v.debug_bounds("find-bar").is_some());
    assert!(v.debug_bounds("replace-row").is_none());
}
#[gpui::test]
fn replace_row_is_hidden_for_a_read_only_document(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa");
    open(&mut v);
    read_only(&o, &mut v);
    assert!(v.debug_bounds("replace-row").is_none());
    o.update(&mut v, |s, cx| {
        s.documents
            .active
            .and_then(|id| s.documents.get_mut(id))
            .unwrap()
            .read_only_reason = None;
        cx.notify();
    });
    v.run_until_parked();
    assert!(v.debug_bounds("replace-row").is_some());
}
#[gpui::test]
fn replace_row_hiding_moves_focus_to_the_find_field(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa");
    open(&mut v);
    v.simulate_keystrokes("tab");
    read_only(&o, &mut v);
    v.simulate_input("z");
    o.read_with(&v, |s, _| {
        let bar = s.find.as_ref().unwrap();
        assert_eq!(bar.focused, Field::Find);
        assert_eq!(bar.query.text(), "z");
        assert_eq!(bar.replacement.text(), "");
    });
    assert_eq!(state(&o, &v).0, "aa");
}
#[gpui::test]
fn tab_moves_between_the_find_and_replace_fields(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa");
    open(&mut v);
    for (key, field) in [
        ("tab", Field::Replace),
        ("tab", Field::Find),
        ("shift-tab", Field::Replace),
        ("shift-tab", Field::Find),
    ] {
        v.simulate_keystrokes(key);
        o.read_with(&v, |s, _| {
            assert_eq!(s.find.as_ref().unwrap().focused, field)
        });
    }
    assert_eq!(state(&o, &v).0, "aa");
}
#[gpui::test]
fn tab_during_composition_commits_it_in_the_find_field(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa");
    open(&mut v);
    v.simulate_input("t");
    o.read_with(&v, |s, _| {
        assert_eq!(s.find.as_ref().unwrap().query.text(), "t")
    });
    v.simulate_keystrokes("cmd-a");
    v.update(|w, app| {
        o.update(app, |s, cx| {
            s.replace_and_mark_text_in_range(None, "tiế", None, w, cx)
        })
    });
    v.simulate_keystrokes("tab");
    v.simulate_input("x");
    o.read_with(&v, |s, _| {
        let bar = s.find.as_ref().unwrap();
        assert_eq!(bar.query.text(), "tiế");
        assert!(bar.query.composition().is_none());
        assert_eq!(bar.replacement.text(), "x");
    });
    assert_eq!(state(&o, &v).0, "aa");
}
#[gpui::test]
fn enter_in_the_replace_field_replaces_the_current_match_and_selects_the_next(
    cx: &mut TestAppContext,
) {
    let (_t, o, mut v) = setup(cx, b"aa aa aa");
    open(&mut v);
    replacement(&mut v, "z");
    v.simulate_keystrokes("enter");
    assert_eq!(
        state(&o, &v),
        ("z aa aa".into(), Selection { anchor: 2, head: 4 })
    );
}
#[gpui::test]
fn replace_is_one_undo_step(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa");
    open(&mut v);
    replacement(&mut v, "z");
    v.simulate_keystrokes("enter");
    undo_document(&o, &mut v);
    assert_eq!(state(&o, &v).0, "aa aa");
    o.read_with(&v, |s, _| {
        assert!(!s.documents.active().unwrap().history.can_undo())
    });
}
#[gpui::test]
fn replace_is_one_document_version_step(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa");
    open(&mut v);
    replacement(&mut v, "z");
    let version = o.read_with(&v, |s, _| s.documents.active().unwrap().version);
    v.simulate_keystrokes("enter");
    o.read_with(&v, |s, _| {
        assert_eq!(s.documents.active().unwrap().version, version + 1)
    });
}
#[gpui::test]
fn replace_with_a_group_reference_uses_the_matched_text(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc abc");
    open(&mut v);
    v.simulate_keystrokes("alt-cmd-r");
    text(&mut v, "(a)(bc)");
    replacement(&mut v, "$2$1");
    v.simulate_keystrokes("enter");
    assert_eq!(state(&o, &v).0, "bca abc");
}
#[gpui::test]
fn replace_with_case_operators_changes_case(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, "tiếng tiếng".as_bytes());
    open(&mut v);
    v.simulate_keystrokes("alt-cmd-r");
    replacement(&mut v, "\\U$0\\E");
    v.simulate_keystrokes("enter");
    assert_eq!(state(&o, &v).0, "TIẾNG tiếng");
}
#[gpui::test]
fn replace_with_an_empty_field_deletes_the_match(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa");
    open(&mut v);
    v.simulate_keystrokes("tab enter");
    assert_eq!(state(&o, &v).0, " aa");
}
#[gpui::test]
fn replacement_containing_the_query_is_not_matched_again_at_the_same_place(
    cx: &mut TestAppContext,
) {
    let (_t, o, mut v) = setup(cx, b"aa aa");
    open(&mut v);
    replacement(&mut v, "aaaa");
    v.simulate_keystrokes("enter");
    assert_eq!(
        state(&o, &v),
        ("aaaa aa".into(), Selection { anchor: 5, head: 7 })
    );
}
#[gpui::test]
fn unknown_group_in_the_replacement_shows_its_message_and_disables_replace(
    cx: &mut TestAppContext,
) {
    let (_t, o, mut v) = setup(cx, b"aa aa");
    open(&mut v);
    v.simulate_keystrokes("alt-cmd-r");
    replacement(&mut v, "$3");
    assert_eq!(counter(&o, &v), "Unknown group $3 in the replacement");
    let bounds = v.debug_bounds("replace-one").unwrap();
    v.simulate_click(bounds.center(), Modifiers::default());
    v.simulate_keystrokes("enter");
    assert_eq!(state(&o, &v).0, "aa aa");
    assert_eq!(
        o.read_with(&v, |s, _| s.documents.active().unwrap().find.ranges.len()),
        2
    );
    text(&mut v, "z");
    v.simulate_keystrokes("enter");
    assert_eq!(state(&o, &v).0, "z aa");
}
#[gpui::test]
fn pattern_message_wins_over_the_replacement_message(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa");
    open(&mut v);
    v.simulate_keystrokes("alt-cmd-r");
    replacement(&mut v, "$3");
    v.simulate_keystrokes("tab");
    text(&mut v, "(?=a)");
    assert_eq!(counter(&o, &v), "Look-around is not supported");
    v.simulate_keystrokes("tab enter");
    assert_eq!(state(&o, &v).0, "aa");
}
#[gpui::test]
fn replace_before_results_arrive_replaces_the_current_match(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa bb bb");
    let release = hold(&o, &mut v);
    open(&mut v);
    text(&mut v, "bb");
    replacement(&mut v, "z");
    v.simulate_keystrokes("enter");
    assert_eq!(state(&o, &v).0, "aa z bb");
    release.send(()).unwrap();
    v.run_until_parked();
    assert_eq!(state(&o, &v).1, Selection { anchor: 5, head: 7 });
}
#[gpui::test]
fn replace_runs_a_pending_syntax_command_first(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa");
    open(&mut v);
    replacement(&mut v, "z");
    let held = pending(&o, &mut v);
    v.simulate_keystrokes("enter");
    assert_eq!(state(&o, &v).0, "// z aa");
    assert_eq!(state(&o, &v).1, Selection { anchor: 5, head: 7 });
    drop(held);
}
#[gpui::test]
fn replace_with_three_carets_leaves_one_selection_on_the_next_match(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa aa");
    select(&o, &mut v, &[(0, 0), (3, 3), (6, 6)]);
    open(&mut v);
    replacement(&mut v, "z");
    v.simulate_keystrokes("enter");
    assert_eq!(
        selections(&o, &v).selections,
        [Selection { anchor: 2, head: 4 }]
    );
}
#[gpui::test]
fn replace_inside_the_scope_stays_inside_it(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa aa");
    select(&o, &mut v, &[(3, 8)]);
    open(&mut v);
    text(&mut v, "aa");
    v.simulate_keystrokes("alt-cmd-l");
    replacement(&mut v, "z");
    v.simulate_keystrokes("enter enter");
    assert_eq!(state(&o, &v).0, "aa z z");
}
#[gpui::test]
fn replace_stays_disabled_on_a_read_only_document_while_the_find_field_has_focus(
    cx: &mut TestAppContext,
) {
    let (_t, o, mut v) = setup(cx, b"aa");
    read_only(&o, &mut v);
    open(&mut v);
    o.read_with(&v, |s, _| {
        let context = s.action_context();
        assert!(!context.read_only && !context.document_writable);
        assert!(!ActionId::ReplaceOne.spec().enabled(&context, true));
        // Isolate the document rule from row visibility for its named falsifier.
        let context = crate::state::actions::ActionContext {
            replace_open: true,
            ..context
        };
        assert!(!ActionId::ReplaceOne.spec().enabled(&context, true));
    });
    v.simulate_keystrokes("tab enter");
    assert_eq!(state(&o, &v).0, "aa");
}
#[gpui::test]
fn typed_text_reaches_the_replace_field_through_the_input_handler(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa");
    open(&mut v);
    v.simulate_keystrokes("tab");
    v.simulate_input("tiếng");
    o.read_with(&v, |s, _| {
        assert_eq!(s.find.as_ref().unwrap().replacement.text(), "tiếng")
    });
    assert_eq!(state(&o, &v).0, "aa");
}
#[gpui::test]
fn backspace_reconstruction_yields_tiếng_in_the_replace_field(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa");
    open(&mut v);
    v.simulate_keystrokes("tab t i e backspace");
    v.simulate_input("ê");
    v.simulate_keystrokes("n backspace backspace e->ến g space");
    o.read_with(&v, |s, _| {
        assert_eq!(s.find.as_ref().unwrap().replacement.text(), "tiếng ")
    });
    assert_eq!(state(&o, &v).0, "aa");
}
#[gpui::test]
fn marked_text_in_the_replace_field_is_committed_before_replacing(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa");
    open(&mut v);
    replacement(&mut v, "t");
    o.read_with(&v, |s, _| {
        assert_eq!(s.find.as_ref().unwrap().replacement.text(), "t")
    });
    v.simulate_keystrokes("cmd-a");
    v.update(|w, app| {
        o.update(app, |s, cx| {
            s.replace_and_mark_text_in_range(None, "tiếng", None, w, cx)
        })
    });
    assert_eq!(state(&o, &v).0, "aa aa");
    // A button command commits and acts; Enter during composition only commits.
    v.update(|w, app| w.dispatch_action(crate::actions::ReplaceOne.boxed_clone(), app));
    assert_eq!(state(&o, &v).0, "tiếng aa");
    o.read_with(&v, |s, _| {
        assert!(s.find.as_ref().unwrap().replacement.composition().is_none())
    });
}
#[gpui::test]
fn replace_in_a_crlf_document_saves_crlf(cx: &mut TestAppContext) {
    let (t, o, mut v) = setup(cx, b"aa\r\naa\r\n");
    open(&mut v);
    v.simulate_keystrokes("alt-cmd-r");
    replacement(&mut v, "a\\nb");
    v.simulate_keystrokes("enter cmd-s");
    v.run_until_parked();
    assert_eq!(state(&o, &v).0, "a\r\nb\r\naa\r\n");
    assert_eq!(
        std::fs::read(t.path().join("a.ts")).unwrap(),
        b"a\r\nb\r\naa\r\n"
    );
}

#[gpui::test]
fn replace_button_and_field_click_use_the_focused_input(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa");
    open(&mut v);
    let bounds = v.debug_bounds("replace-field").unwrap();
    v.simulate_click(bounds.center(), Modifiers::default());
    v.simulate_input("z");
    let bounds = v.debug_bounds("replace-one").unwrap();
    v.simulate_click(bounds.center(), Modifiers::default());
    assert_eq!(state(&o, &v).0, "z aa");
    o.read_with(&v, |s, _| {
        assert!(s.find_focused());
        assert_eq!(s.find.as_ref().unwrap().focused, Field::Replace);
        assert_eq!(s.find.as_ref().unwrap().query.text(), "aa");
    });
}

#[gpui::test]
fn enter_during_replace_composition_only_commits_the_field(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa");
    open(&mut v);
    replacement(&mut v, "t");
    o.read_with(&v, |s, _| {
        assert_eq!(s.find.as_ref().unwrap().replacement.text(), "t")
    });
    v.simulate_keystrokes("cmd-a");
    v.update(|w, app| {
        o.update(app, |s, cx| {
            s.replace_and_mark_text_in_range(None, "tiếng", None, w, cx)
        })
    });
    v.simulate_keystrokes("enter");
    assert_eq!(state(&o, &v).0, "aa aa");
    o.read_with(&v, |s, _| {
        let input = &s.find.as_ref().unwrap().replacement;
        assert_eq!(input.text(), "tiếng");
        assert!(input.composition().is_none());
    });
    v.simulate_keystrokes("enter");
    assert_eq!(state(&o, &v).0, "tiếng aa");
}

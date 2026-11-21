use crate::{
    foundation::Foundation,
    input::tests::{setup, state},
    state::{find::Field, theme::Appearance},
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{
    AppContext, Bounds, ClipboardItem, Entity, EntityInputHandler, Modifiers, TestAppContext,
    VisualTestContext, point, size,
};
use tempest_text::{Selection, SelectionSet};

fn query(owner: &Entity<Foundation>, v: &VisualTestContext) -> String {
    owner.read_with(v, |s, _| s.find.as_ref().unwrap().query.text())
}
fn selections(owner: &Entity<Foundation>, v: &VisualTestContext) -> SelectionSet {
    owner.read_with(v, |s, _| s.documents.active().unwrap().selections.clone())
}
fn select(owner: &Entity<Foundation>, v: &mut VisualTestContext, ranges: &[(usize, usize)]) {
    owner.update(v, |s, cx| {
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
fn open(v: &mut VisualTestContext) {
    v.simulate_keystrokes("cmd-f");
    v.run_until_parked();
}
fn hold_syntax(
    owner: &Entity<Foundation>,
    v: &mut VisualTestContext,
) -> crate::state::syntax::SyntaxJob {
    owner.update(v, |s, _| {
        let doc = s
            .documents
            .active
            .and_then(|id| s.documents.get_mut(id))
            .unwrap();
        doc.syntax = Default::default();
        doc.syntax
            .request(
                tempest_syntax::language_for_path(&doc.path).unwrap(),
                doc.buffer.as_ref().unwrap().snapshot(),
                doc.version,
                vec![0..0],
            )
            .unwrap()
    })
}

#[gpui::test]
fn cmd_f_opens_the_bar_with_focus_in_the_find_field(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"word");
    open(&mut v);
    o.read_with(&v, |s, _| {
        assert!(s.find_open() && s.find_focused());
        assert_eq!(s.find.as_ref().unwrap().focused, Field::Find);
        assert!(!s.editor_focused());
    });
    assert!(v.debug_bounds("find-bar").is_some());
}
#[gpui::test]
fn cmd_f_seeds_the_query_from_a_single_line_selection(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"one two");
    select(&o, &mut v, &[(4, 7)]);
    open(&mut v);
    assert_eq!(query(&o, &v), "two");
    o.read_with(&v, |s, _| {
        assert_eq!(
            s.find.as_ref().unwrap().query.selections.selections[0],
            Selection { anchor: 0, head: 3 }
        )
    });
}
#[gpui::test]
fn cmd_f_with_a_caret_seeds_the_word_under_it(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"one two");
    select(&o, &mut v, &[(5, 5)]);
    open(&mut v);
    assert_eq!(query(&o, &v), "two");
}
#[gpui::test]
fn multi_line_selection_seeds_nothing(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"one\ntwo");
    select(&o, &mut v, &[(0, 7)]);
    open(&mut v);
    assert_eq!(query(&o, &v), "");
}
#[gpui::test]
fn escape_closes_the_bar_and_focuses_the_editor(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"word");
    open(&mut v);
    v.simulate_keystrokes("escape");
    o.read_with(&v, |s, _| assert!(!s.find_open() && s.editor_focused()));
    assert!(v.debug_bounds("find-bar").is_none());
}
#[gpui::test]
fn escape_in_the_editor_closes_an_open_bar(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"word");
    open(&mut v);
    v.update(|w, app| o.update(app, |s, cx| s.focus_editor(w, cx)));
    v.run_until_parked();
    let before = selections(&o, &v);
    v.simulate_keystrokes("escape");
    o.read_with(&v, |s, _| assert!(!s.find_open()));
    assert_eq!(selections(&o, &v), before);
}
#[gpui::test]
fn escape_with_three_carets_collapses_them_before_closing_the_bar(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"a b c");
    select(&o, &mut v, &[(0, 0), (2, 2), (4, 4)]);
    open(&mut v);
    v.update(|w, app| o.update(app, |s, cx| s.focus_editor(w, cx)));
    v.run_until_parked();
    v.simulate_keystrokes("escape");
    assert_eq!(selections(&o, &v).selections.len(), 1);
    o.read_with(&v, |s, _| assert!(s.find_open()));
    v.simulate_keystrokes("escape");
    o.read_with(&v, |s, _| assert!(!s.find_open()));
}
#[gpui::test]
fn escape_during_an_editor_composition_keeps_the_bar_open(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"");
    open(&mut v);
    v.update(|w, app| o.update(app, |s, cx| s.focus_editor(w, cx)));
    v.run_until_parked();
    v.simulate_input("a");
    assert_eq!(state(&o, &v).0, "a");
    v.update(|w, app| {
        o.update(app, |s, cx| {
            s.replace_and_mark_text_in_range(None, "ế", None, w, cx)
        })
    });
    v.simulate_keystrokes("escape");
    o.read_with(&v, |s, _| assert!(s.find_open()));
}
#[gpui::test]
fn closing_the_last_tab_closes_the_bar(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"word");
    open(&mut v);
    v.simulate_keystrokes("cmd-w");
    v.run_until_parked();
    o.read_with(&v, |s, _| {
        assert!(s.documents.active().is_none() && !s.find_open())
    });
}
#[gpui::test]
fn opening_the_bar_keeps_the_top_visible_line(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, "word\n".repeat(500).as_bytes());
    select(&o, &mut v, &[(1000, 1000)]);
    v.run_until_parked();
    o.update(&mut v, |s, cx| s.scroll_editor(0., 4000., cx));
    v.run_until_parked();
    let before = o.read_with(&v, |s, _| s.documents.active().unwrap().viewport.borrow().y);
    open(&mut v);
    assert_eq!(
        o.read_with(&v, |s, _| s.documents.active().unwrap().viewport.borrow().y),
        before
    );
}
#[gpui::test]
fn opening_the_bar_changes_no_selection_with_three_carets(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"a b c");
    select(&o, &mut v, &[(0, 0), (2, 2), (4, 4)]);
    let before = selections(&o, &v);
    open(&mut v);
    assert_eq!(selections(&o, &v), before);
}
#[gpui::test]
fn click_in_the_find_field_focuses_it_and_places_the_caret(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abcd");
    open(&mut v);
    let at = v.update(|w, app| {
        o.update(app, |s, cx| {
            let b = s.input.line_bounds.unwrap();
            let p = s.bounds_for_range(1..1, b, w, cx).unwrap();
            point(p.origin.x, p.origin.y + p.size.height / 2.)
        })
    });
    v.update(|w, app| o.update(app, |s, cx| s.focus_editor(w, cx)));
    v.run_until_parked();
    v.simulate_click(at, Modifiers::default());
    o.read_with(&v, |s, _| {
        assert!(s.find_focused());
        assert_eq!(
            s.find.as_ref().unwrap().query.selections.selections[0],
            Selection::caret(1)
        );
    });
}
#[gpui::test]
fn click_in_the_editor_keeps_the_bar_open_and_types_into_the_document(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"word");
    open(&mut v);
    let b = o.read_with(&v, |s, _| s.input.bounds.unwrap().1);
    v.simulate_click(
        point(b.origin.x + length(100.), b.origin.y + length(10.)),
        Modifiers::default(),
    );
    v.simulate_input("!");
    o.read_with(&v, |s, _| assert!(s.find_open() && s.editor_focused()));
    assert!(state(&o, &v).0.contains('!'));
    assert_eq!(query(&o, &v), "word");
}
#[gpui::test]
fn quick_open_over_the_bar_returns_to_the_editor_and_keeps_the_query(cx: &mut TestAppContext) {
    let (t, o, mut v) = setup(cx, b"word");
    o.update(&mut v, |s, cx| s.open_project(t.path().to_path_buf(), cx));
    v.run_until_parked();
    open(&mut v);
    v.simulate_input("needle");
    v.simulate_keystrokes("cmd-p");
    v.run_until_parked();
    o.read_with(&v, |s, _| assert!(s.popup.is_some()));
    v.simulate_keystrokes("escape");
    o.read_with(&v, |s, _| assert!(s.editor_focused() && s.find_open()));
    assert_eq!(query(&o, &v), "needle");
}
#[gpui::test]
fn tab_in_the_find_field_does_not_move_focus_out_of_the_shell(cx: &mut TestAppContext) {
    let t = tempfile::tempdir().unwrap();
    let path = t.path().join("a.ts");
    std::fs::write(&path, "").unwrap();
    cx.update(|app| {
        gpui_component::init(app);
        app.set_global(ThemeAdapter::new(Appearance::Dark));
        app.bind_keys(crate::actions::key_bindings(app));
    });
    let mut owner = None;
    let window = cx.add_window(|w, cx| {
        let view = cx.new(|cx| {
            let mut s = Foundation::new(w, cx);
            s.open_document(path, cx);
            s.focus_editor(w, cx);
            s
        });
        owner = Some(view.clone());
        gpui_component::Root::new(view, w, cx)
    });
    cx.run_until_parked();
    let o = owner.unwrap();
    let mut v = VisualTestContext::from_window(window.into(), cx);
    open(&mut v);
    v.simulate_keystrokes("tab Q shift-tab R");
    assert_eq!(query(&o, &v), "QR");
    assert_eq!(state(&o, &v).0, "");
    o.read_with(&v, |s, _| assert!(s.find_focused()));
}
#[gpui::test]
fn pending_comment_runs_before_the_find_field_takes_focus(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"alpha");
    let held = hold_syntax(&o, &mut v);
    v.simulate_keystrokes("cmd-/");
    o.read_with(&v, |s, _| {
        assert!(
            s.documents
                .active()
                .unwrap()
                .syntax
                .pending_command
                .is_some()
        )
    });
    v.simulate_keystrokes("cmd-f");
    assert_eq!(state(&o, &v).0, "// alpha");
    o.read_with(&v, |s, _| assert!(s.find_focused()));
    drop(held);
}
#[gpui::test]
fn pending_syntax_command_never_commits_find_field_marked_text(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"alpha");
    open(&mut v);
    v.simulate_input("a");
    assert_eq!(query(&o, &v), "a");
    v.update(|w, app| {
        o.update(app, |s, cx| {
            s.replace_and_mark_text_in_range(None, "ế", None, w, cx)
        })
    });
    let held = hold_syntax(&o, &mut v);
    o.update(&mut v, |s, cx| {
        assert!(s.defer_syntax_command(crate::state::actions::ActionId::ToggleComment, cx))
    });
    v.executor()
        .advance_clock(std::time::Duration::from_millis(100));
    v.run_until_parked();
    assert_eq!(state(&o, &v).0, "// alpha");
    assert_eq!(query(&o, &v), "aế");
    o.read_with(&v, |s, _| {
        assert!(s.find.as_ref().unwrap().query.composition().is_some())
    });
    drop(held);
}
#[gpui::test]
fn typed_text_reaches_the_find_field_through_the_input_handler(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"original");
    open(&mut v);
    v.simulate_input("tiếng");
    assert_eq!(query(&o, &v), "tiếng");
    assert_eq!(state(&o, &v).0, "original");
}
#[gpui::test]
fn backspace_reconstruction_yields_tiếng_in_the_find_field(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"original");
    open(&mut v);
    v.simulate_keystrokes("t i e backspace");
    v.simulate_input("ê");
    v.simulate_keystrokes("n backspace backspace");
    v.simulate_input("ến");
    v.simulate_keystrokes("g space");
    assert_eq!(query(&o, &v), "tiếng ");
    assert_eq!(state(&o, &v).0, "original");
}
#[gpui::test]
fn marked_text_in_the_find_field_is_underlined_and_not_in_the_document(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"original");
    open(&mut v);
    v.simulate_input("a");
    assert_eq!(query(&o, &v), "a");
    v.update(|w, app| {
        o.update(app, |s, cx| {
            s.replace_and_mark_text_in_range(None, "ế", None, w, cx)
        })
    });
    v.run_until_parked();
    v.update(|w, app| {
        o.update(app, |s, cx| {
            let rect = s
                .bounds_for_range(1..2, s.input.line_bounds.unwrap(), w, cx)
                .unwrap();
            let a = cx.global::<ThemeAdapter>();
            let line = Bounds::new(
                point(
                    rect.origin.x,
                    rect.origin.y + rect.size.height - length(a.scales.border.hairline),
                ),
                size(rect.size.width, length(a.scales.border.hairline)),
            );
            let expected = Bounds::from_corners(
                w.pixel_snap_point(line.origin),
                w.pixel_snap_point(line.bottom_right()),
            )
            .scale(w.scale_factor());
            assert!(
                w.painted_quads()
                    .iter()
                    .any(|q| q.background == color(a.theme.color.text_primary).into()
                        && q.bounds == expected)
            );
            assert!(s.find.as_ref().unwrap().query.composition().is_some());
        })
    });
    assert_eq!(state(&o, &v).0, "original");
}
#[gpui::test]
fn enter_during_composition_in_the_find_field_only_commits(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa");
    open(&mut v);
    v.simulate_input("a");
    assert_eq!(query(&o, &v), "a");
    let before = selections(&o, &v);
    v.update(|w, app| {
        o.update(app, |s, cx| {
            s.replace_and_mark_text_in_range(None, "a", None, w, cx)
        })
    });
    v.simulate_keystrokes("enter");
    assert_eq!(query(&o, &v), "aa");
    assert_eq!(selections(&o, &v), before);
    o.read_with(&v, |s, _| {
        assert!(s.find.as_ref().unwrap().query.composition().is_none())
    });
}
#[gpui::test]
fn cmd_f_during_composition_commits_before_seeding(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"word");
    open(&mut v);
    v.simulate_input("a");
    assert_eq!(query(&o, &v), "a");
    v.update(|w, app| {
        o.update(app, |s, cx| {
            s.replace_and_mark_text_in_range(None, "ế", None, w, cx)
        })
    });
    v.simulate_keystrokes("cmd-f");
    assert_eq!(query(&o, &v), "word");
    o.read_with(&v, |s, _| {
        assert!(s.find.as_ref().unwrap().query.composition().is_none())
    });
    assert_eq!(state(&o, &v).0, "word");
}
#[gpui::test]
fn plain_letters_in_the_find_field_reach_it_unchanged(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"original");
    open(&mut v);
    v.simulate_keystrokes("a b C d");
    assert_eq!(query(&o, &v), "abCd");
}
#[gpui::test]
fn cmd_a_in_the_find_field_selects_the_query_not_the_document(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"original");
    open(&mut v);
    let before = selections(&o, &v);
    v.simulate_input("abc");
    v.simulate_keystrokes("cmd-a");
    o.read_with(&v, |s, _| {
        assert_eq!(
            s.find.as_ref().unwrap().query.selections.selections[0].range(),
            0..3
        )
    });
    assert_eq!(selections(&o, &v), before);
}
#[gpui::test]
fn cmd_z_in_the_find_field_undoes_the_query_edit(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"original");
    open(&mut v);
    v.simulate_input("x");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(query(&o, &v), "original");
    assert_eq!(state(&o, &v).0, "original");
}
#[gpui::test]
fn paste_into_the_find_field_flattens_line_breaks(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"original");
    open(&mut v);
    v.update(|_, app| app.write_to_clipboard(ClipboardItem::new_string("a\r\nb\nc\rd".into())));
    v.simulate_keystrokes("cmd-v");
    assert_eq!(query(&o, &v), "a b c d");
}
#[gpui::test]
fn arrow_keys_in_the_find_field_do_not_move_the_document_caret(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"original");
    open(&mut v);
    let before = selections(&o, &v);
    v.simulate_keystrokes("left right home end up down");
    assert_eq!(selections(&o, &v), before);
}
#[gpui::test]
fn cmd_d_does_nothing_while_the_find_field_has_focus(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"word word word");
    open(&mut v);
    let before = selections(&o, &v);
    v.simulate_keystrokes("cmd-d");
    assert_eq!(selections(&o, &v), before);
    assert_eq!(query(&o, &v), "word");
}

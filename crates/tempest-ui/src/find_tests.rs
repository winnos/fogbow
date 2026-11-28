use crate::{
    foundation::Foundation,
    input::tests::{setup, state},
    state::{find::Field, theme::Appearance},
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{
    AppContext, Bounds, ClipboardItem, Entity, EntityInputHandler, Modifiers, Styled,
    TestAppContext, VisualTestContext, point, size,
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

fn set_query(v: &mut VisualTestContext, text: &str) {
    v.simulate_keystrokes("cmd-a");
    if text.is_empty() {
        v.simulate_keystrokes("backspace");
    } else {
        v.simulate_input(text);
    }
    v.run_until_parked();
}
fn matches(o: &Entity<Foundation>, v: &VisualTestContext) -> Vec<std::ops::Range<usize>> {
    o.read_with(v, |s, _| {
        s.documents.active().unwrap().find.ranges.as_ref().clone()
    })
}
fn counter(o: &Entity<Foundation>, v: &VisualTestContext) -> String {
    o.read_with(v, |s, _| s.find.as_ref().unwrap().counter.text())
}
fn hold_find(
    o: &Entity<Foundation>,
    v: &mut VisualTestContext,
) -> (
    futures::channel::oneshot::Sender<()>,
    std::rc::Rc<std::cell::Cell<bool>>,
) {
    let (tx, rx) = futures::channel::oneshot::channel();
    let ready = std::rc::Rc::new(std::cell::Cell::new(false));
    o.update(v, |s, _| s.find_gate = Some((rx, ready.clone())));
    (tx, ready)
}
fn find_fills(v: &mut VisualTestContext) -> (usize, usize) {
    v.update(|w, cx| {
        let c = &cx.global::<ThemeAdapter>().theme.color;
        (
            w.painted_quads()
                .iter()
                .filter(|q| q.background == color(c.editor_find_match).into())
                .count(),
            w.painted_quads()
                .iter()
                .filter(|q| q.background == color(c.editor_find_match_current).into())
                .count(),
        )
    })
}
#[gpui::test]
fn zero_width_current_match_at_eof_paints_fill_and_outline(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc");
    open(&mut v);
    v.simulate_keystrokes("alt-cmd-r");
    set_query(&mut v, "$");
    assert_eq!(matches(&o, &v), [3..3]);
    assert_eq!(counter(&o, &v), "1 of 1");
    assert_eq!(find_fills(&mut v), (0, 1));
    v.update(|w, cx| {
        let c = &cx.global::<ThemeAdapter>().theme.color;
        let quads = w.painted_quads();
        let fill = quads
            .iter()
            .find(|q| q.background == color(c.editor_find_match_current).into())
            .unwrap();
        assert_eq!(
            quads
                .iter()
                .filter(
                    |q| q.border_color == color(c.editor_find_match_current_border)
                        && q.bounds == fill.bounds
                )
                .count(),
            1
        );
    });
}

#[gpui::test]
fn typing_a_query_highlights_every_visible_match(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa aa");
    open(&mut v);
    set_query(&mut v, "aa");
    assert_eq!(matches(&o, &v), [0..2, 3..5, 6..8]);
    assert_eq!(find_fills(&mut v), (2, 1));
}
#[gpui::test]
fn matches_outside_the_viewport_paint_nothing(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, format!("aa\n{}aa", "\n".repeat(400)).as_bytes());
    open(&mut v);
    set_query(&mut v, "aa");
    assert_eq!(matches(&o, &v).len(), 2);
    assert_eq!(find_fills(&mut v), (0, 1));
}
#[gpui::test]
fn current_match_uses_its_own_tokens(cx: &mut TestAppContext) {
    let (_t, _o, mut v) = setup(cx, b"aa aa");
    open(&mut v);
    for appearance in [Appearance::Dark, Appearance::Light] {
        v.update(|_, app| app.set_global(ThemeAdapter::new(appearance)));
        set_query(&mut v, "aa");
        assert_eq!(find_fills(&mut v), (1, 1));
        v.update(|w, cx| {
            assert!(w.painted_quads().iter().any(|q| {
                q.border_color
                    == color(
                        cx.global::<ThemeAdapter>()
                            .theme
                            .color
                            .editor_find_match_current_border,
                    )
            }))
        });
    }
}
fn selected_paint(cx: &mut TestAppContext, focused: bool) {
    let (_t, o, mut v) = setup(cx, b"aa aa");
    select(&o, &mut v, &[(0, 2)]);
    open(&mut v);
    if focused {
        v.update(|w, app| o.update(app, |s, cx| s.focus_editor(w, cx)));
        v.run_until_parked();
    }
    v.update(|w, cx| {
        let c = &cx.global::<ThemeAdapter>().theme.color;
        let editor = o.read(cx).input.bounds.unwrap().1.scale(w.scale_factor());
        let quads = w
            .painted_quads()
            .into_iter()
            .filter(|q| q.bounds.origin.y >= editor.origin.y)
            .collect::<Vec<_>>();
        let fill = quads
            .iter()
            .position(|q| q.background == color(c.editor_find_match_current).into())
            .unwrap();
        let selection = quads
            .iter()
            .position(|q| {
                q.background
                    == color(if focused {
                        c.editor_selection
                    } else {
                        c.editor_selection_inactive
                    })
                    .into()
                    && q.bounds.size.height
                        == length(cx.global::<ThemeAdapter>().scales.typography.code_md.line)
                            .scale(w.scale_factor())
            })
            .unwrap();
        let outline = quads
            .iter()
            .position(|q| q.border_color == color(c.editor_find_match_current_border))
            .unwrap();
        assert!(
            fill < selection && selection < outline,
            "fill {fill}, selection {selection}, outline {outline}"
        );
    });
}
#[gpui::test]
fn current_match_outline_is_painted_above_selections(cx: &mut TestAppContext) {
    selected_paint(cx, false);
}
#[gpui::test]
fn match_fill_is_painted_below_selections_and_text(cx: &mut TestAppContext) {
    selected_paint(cx, true);
}
#[gpui::test]
fn counter_shows_the_current_index_and_total(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa aa");
    select(&o, &mut v, &[(3, 3)]);
    open(&mut v);
    assert_eq!(counter(&o, &v), "2 of 3");
}
#[gpui::test]
fn query_without_matches_shows_no_results(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"alpha");
    open(&mut v);
    set_query(&mut v, "none");
    assert_eq!(counter(&o, &v), "No results");
    assert!(matches(&o, &v).is_empty());
}
#[gpui::test]
fn no_results_dims_the_navigation_buttons(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"alpha");
    open(&mut v);
    set_query(&mut v, "none");
    assert_eq!(counter(&o, &v), "No results");
    o.read_with(&v, |s, cx| {
        let a = cx.global::<ThemeAdapter>();
        for previous in [true, false] {
            let mut button =
                crate::find::find_navigation_button(previous, &s.find.as_ref().unwrap().counter, a);
            assert_eq!(
                button.style().text.color,
                Some(color(a.theme.color.text_disabled))
            );
        }
    });
}
#[gpui::test]
fn empty_query_clears_highlights_and_counter(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"alpha alpha");
    open(&mut v);
    set_query(&mut v, "");
    assert_eq!(counter(&o, &v), "");
    assert!(matches(&o, &v).is_empty());
    assert_eq!(find_fills(&mut v), (0, 0));
}
#[gpui::test]
fn results_of_a_superseded_query_are_never_shown(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa bb bb");
    let (release, ready) = hold_find(&o, &mut v);
    open(&mut v);
    assert!(ready.get());
    set_query(&mut v, "bb");
    assert!(matches(&o, &v).is_empty());
    let (latest, latest_ready) = hold_find(&o, &mut v);
    release.send(()).unwrap();
    v.run_until_parked();
    assert!(latest_ready.get());
    assert!(
        matches(&o, &v).is_empty(),
        "superseded results must never publish while the latest job is held"
    );
    assert_eq!(find_fills(&mut v), (0, 0));
    latest.send(()).unwrap();
    v.run_until_parked();
    assert_eq!(matches(&o, &v), [3..5, 6..8]);
    assert_eq!(counter(&o, &v), "1 of 2");
}
#[gpui::test]
fn only_one_search_job_runs_at_a_time(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa bb cc");
    let (release, ready) = hold_find(&o, &mut v);
    open(&mut v);
    assert!(ready.get());
    let first = o.read_with(&v, |s, _| {
        s.find
            .as_ref()
            .unwrap()
            .requests
            .running
            .as_ref()
            .unwrap()
            .id
    });
    set_query(&mut v, "bb");
    set_query(&mut v, "cc");
    o.read_with(&v, |s, _| {
        let r = &s.find.as_ref().unwrap().requests;
        assert_eq!(r.running.as_ref().unwrap().id, first);
        assert_eq!(r.queued.as_ref().unwrap().key.query, "cc");
    });
    release.send(()).unwrap();
    v.run_until_parked();
    assert_eq!(matches(&o, &v), [6..8]);
}
#[gpui::test]
fn typing_in_the_find_field_changes_no_selection(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa bb aa");
    select(&o, &mut v, &[(0, 0), (3, 3), (6, 6)]);
    let before = selections(&o, &v);
    open(&mut v);
    set_query(&mut v, "aa");
    assert_eq!(selections(&o, &v), before);
}
#[gpui::test]
fn async_results_do_not_touch_history_pairs_or_the_occurrence_session(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa");
    v.simulate_keystrokes("cmd-d");
    open(&mut v);
    let before = selections(&o, &v);
    let version = o.read_with(&v, |s, _| s.documents.active().unwrap().version);
    set_query(&mut v, "a");
    o.update(&mut v, |s, _| {
        let d = s.documents.active().unwrap();
        assert_eq!(d.version, version);
        assert!(!d.history.can_undo());
        assert!(s.occurrences.is_some());
        assert!(
            s.history
                .target(crate::state::navigation::Direction::Back)
                .is_none()
        );
        assert!(
            s.history
                .target(crate::state::navigation::Direction::Forward)
                .is_none()
        );
    });
    assert_eq!(selections(&o, &v), before);
    // Prove that a real auto-pair still deletes together after results apply.
    let (_t, o, mut v) = setup(cx, b"");
    v.simulate_keystrokes("(");
    open(&mut v);
    set_query(&mut v, "(");
    v.update(|w, app| o.update(app, |s, cx| s.focus_editor(w, cx)));
    v.run_until_parked();
    v.simulate_keystrokes("backspace");
    assert_eq!(state(&o, &v).0, "");
}
#[gpui::test]
fn editing_the_document_keeps_highlights_on_their_text_before_the_new_results_arrive(
    cx: &mut TestAppContext,
) {
    let (_t, o, mut v) = setup(cx, b"aa aa");
    open(&mut v);
    let (release, ready) = hold_find(&o, &mut v);
    v.update(|w, app| o.update(app, |s, cx| s.focus_editor(w, cx)));
    v.run_until_parked();
    v.simulate_input("!");
    assert!(ready.get());
    assert_eq!(matches(&o, &v), [1..3, 4..6]);
    assert_eq!(find_fills(&mut v), (1, 1));
    release.send(()).unwrap();
    v.run_until_parked();
    assert_eq!(matches(&o, &v), [1..3, 4..6]);
}
#[gpui::test]
fn editing_with_the_bar_open_does_not_scroll_to_the_current_match(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, format!("tag\n{}", "line\n".repeat(500)).as_bytes());
    open(&mut v);
    select(&o, &mut v, &[(1004, 1004)]);
    v.update(|w, app| o.update(app, |s, cx| s.focus_editor(w, cx)));
    v.run_until_parked();
    let before = o.read_with(&v, |s, _| s.documents.active().unwrap().viewport.borrow().y);
    let (release, ready) = hold_find(&o, &mut v);
    v.simulate_input("!");
    assert!(ready.get());
    release.send(()).unwrap();
    v.run_until_parked();
    assert_eq!(
        o.read_with(&v, |s, _| s.documents.active().unwrap().viewport.borrow().y),
        before
    );
}
#[gpui::test]
fn typing_above_the_current_match_keeps_it_current(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa");
    select(&o, &mut v, &[(3, 3)]);
    open(&mut v);
    select(&o, &mut v, &[(0, 0)]);
    v.update(|w, app| o.update(app, |s, cx| s.focus_editor(w, cx)));
    v.run_until_parked();
    v.simulate_input("!");
    v.run_until_parked();
    o.read_with(&v, |s, _| {
        assert_eq!(s.documents.active().unwrap().find.current, Some(4..6))
    });
    assert_eq!(counter(&o, &v), "2 of 2");
}
#[gpui::test]
fn changing_the_query_scrolls_to_the_current_match(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, format!("{}needle", "line\n".repeat(400)).as_bytes());
    open(&mut v);
    set_query(&mut v, "needle");
    assert!(o.read_with(&v, |s, _| s.documents.active().unwrap().viewport.borrow().y) > 0.);
    assert_eq!(find_fills(&mut v), (0, 1));
}
#[gpui::test]
fn highlights_after_the_caret_follow_the_editor_marked_text(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b" aa");
    open(&mut v);
    set_query(&mut v, "aa");
    v.update(|w, app| o.update(app, |s, cx| s.focus_editor(w, cx)));
    v.run_until_parked();
    v.simulate_input("x");
    assert_eq!(state(&o, &v).0, "x aa");
    let before = v.update(|w, cx| {
        let c = color(
            cx.global::<ThemeAdapter>()
                .theme
                .color
                .editor_find_match_current,
        );
        w.painted_quads()
            .iter()
            .find(|q| q.background == c.into())
            .unwrap()
            .bounds
            .origin
            .x
    });
    v.update(|w, app| {
        o.update(app, |s, cx| {
            s.replace_and_mark_text_in_range(None, "ế", None, w, cx)
        })
    });
    v.run_until_parked();
    let after = v.update(|w, cx| {
        let c = color(
            cx.global::<ThemeAdapter>()
                .theme
                .color
                .editor_find_match_current,
        );
        w.painted_quads()
            .iter()
            .find(|q| q.background == c.into())
            .unwrap()
            .bounds
            .origin
            .x
    });
    assert!(after > before);
    assert_eq!(matches(&o, &v), [2..4]);
}
#[gpui::test]
fn marked_text_in_the_find_field_searches_the_visible_query(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, "aế a".as_bytes());
    open(&mut v);
    v.simulate_input("a");
    assert_eq!(query(&o, &v), "a");
    v.update(|w, app| {
        o.update(app, |s, cx| {
            s.replace_and_mark_text_in_range(None, "ế", None, w, cx)
        })
    });
    v.run_until_parked();
    assert_eq!(matches(&o, &v), [0..4]);
    assert_eq!(state(&o, &v).0, "aế a");
}
#[gpui::test]
fn switching_tabs_searches_the_new_document_and_clears_the_old_marks(cx: &mut TestAppContext) {
    let (t, o, mut v) = setup(cx, b"aa aa");
    open(&mut v);
    let old = o.read_with(&v, |s, _| s.documents.active.unwrap());
    let p = t.path().join("b.ts");
    std::fs::write(&p, "xx aa").unwrap();
    o.update(&mut v, |s, cx| s.open_document(p, cx));
    v.run_until_parked();
    assert_eq!(matches(&o, &v), [3..5]);
    o.read_with(&v, |s, _| {
        assert!(s.documents.get(old).unwrap().find.ranges.is_empty())
    });
}
#[gpui::test]
fn tab_switch_takes_the_anchor_from_the_new_documents_caret(cx: &mut TestAppContext) {
    let (t, o, mut v) = setup(cx, b"aa");
    let first = o.read_with(&v, |s, _| s.documents.active.unwrap());
    let p = t.path().join("b.ts");
    std::fs::write(&p, "aa aa").unwrap();
    o.update(&mut v, |s, cx| s.open_document(p, cx));
    v.run_until_parked();
    let second = o.read_with(&v, |s, _| s.documents.active.unwrap());
    select(&o, &mut v, &[(3, 3)]);
    v.update(|w, app| o.update(app, |s, cx| s.switch_document(first, w, cx)));
    v.run_until_parked();
    open(&mut v);
    v.update(|w, app| o.update(app, |s, cx| s.switch_document(second, w, cx)));
    v.run_until_parked();
    assert_eq!(counter(&o, &v), "2 of 2");
}
#[gpui::test]
fn closing_the_bar_removes_highlights_and_cancels_the_job(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa");
    let (release, ready) = hold_find(&o, &mut v);
    open(&mut v);
    assert!(ready.get());
    v.simulate_keystrokes("escape");
    assert_eq!(find_fills(&mut v), (0, 0));
    assert!(matches(&o, &v).is_empty());
    o.read_with(&v, |s, _| {
        assert!(
            s.find
                .as_ref()
                .unwrap()
                .requests
                .running
                .as_ref()
                .unwrap()
                .cancelled
                .load(std::sync::atomic::Ordering::Relaxed)
        )
    });
    release.send(()).unwrap();
    v.run_until_parked();
    assert!(matches(&o, &v).is_empty());
}
#[gpui::test]
fn find_works_in_a_read_only_document(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa");
    o.update(&mut v, |s, _| {
        s.documents
            .active
            .and_then(|id| s.documents.get_mut(id))
            .unwrap()
            .read_only_reason = Some("locked".into())
    });
    open(&mut v);
    assert_eq!(matches(&o, &v), [0..2, 3..5]);
}
#[gpui::test]
fn find_works_in_a_large_file_document(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa");
    o.update(&mut v, |s, _| {
        s.documents
            .active
            .and_then(|id| s.documents.get_mut(id))
            .unwrap()
            .mode = crate::state::file_policy::FileMode::Large {
            size_bytes: 20_000_001,
        }
    });
    open(&mut v);
    assert_eq!(matches(&o, &v), [0..2, 3..5]);
}
#[gpui::test]
fn match_list_stops_at_the_limit_and_the_counter_says_so(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, "a ".repeat(20_002).as_bytes());
    open(&mut v);
    assert_eq!(matches(&o, &v).len(), 20_000);
    assert_eq!(counter(&o, &v), "1 of 20000+");
}
#[gpui::test]
fn matches_in_a_crlf_document_are_highlighted_at_the_right_columns(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa\r\naa\r\n");
    open(&mut v);
    assert_eq!(matches(&o, &v), [0..2, 3..5]);
    assert_eq!(find_fills(&mut v), (1, 1));
}

#[gpui::test]
fn enter_goes_to_the_match_after_the_current_one_and_selects_it(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa aa");
    open(&mut v);
    v.simulate_keystrokes("enter");
    assert_eq!(state(&o, &v).1.range(), 3..5);
    o.read_with(&v, |s, _| assert!(s.find_focused()));
}
#[gpui::test]
fn shift_enter_goes_to_the_previous_match(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa aa");
    select(&o, &mut v, &[(3, 3)]);
    open(&mut v);
    v.simulate_keystrokes("shift-enter");
    assert_eq!(state(&o, &v).1.range(), 0..2);
}
#[gpui::test]
fn navigation_wraps_at_both_ends(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa");
    open(&mut v);
    v.simulate_keystrokes("shift-enter");
    assert_eq!(state(&o, &v).1.range(), 3..5);
    v.simulate_keystrokes("enter");
    assert_eq!(state(&o, &v).1.range(), 0..2);
}
#[gpui::test]
fn navigation_lands_only_on_highlighted_matches(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aaaaa");
    open(&mut v);
    set_query(&mut v, "aa");
    assert_eq!(matches(&o, &v), [0..2, 2..4]);
    for key in ["enter", "enter", "shift-enter", "shift-enter"] {
        v.simulate_keystrokes(key);
        assert!(matches(&o, &v).contains(&state(&o, &v).1.range()));
    }
}
#[gpui::test]
fn repeated_find_next_on_a_line_start_pattern_walks_line_by_line(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa\nbb\ncc");
    open(&mut v);
    o.update(&mut v, |s, _| s.find.as_mut().unwrap().options.regex = true);
    set_query(&mut v, "^");
    for from in [3, 6, 0] {
        v.simulate_keystrokes("enter");
        assert_eq!(state(&o, &v).1, Selection::caret(from));
    }
}
#[gpui::test]
fn closed_bar_find_next_seeks_from_the_selection_end(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa aa");
    open(&mut v);
    v.simulate_keystrokes("escape");
    for (anchor, head, expected) in [
        (0, 0, 0..2),
        (1, 1, 3..5),
        (2, 2, 3..5),
        (7, 7, 0..2),
        (0, 2, 3..5),
        (5, 3, 6..8),
    ] {
        select(&o, &mut v, &[(anchor, head)]);
        v.simulate_keystrokes("cmd-g");
        assert_eq!(
            state(&o, &v).1.range(),
            expected,
            "selection {anchor}..{head}"
        );
    }
}

#[gpui::test]
fn closed_bar_find_previous_seeks_from_the_selection_start(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa aa");
    open(&mut v);
    v.simulate_keystrokes("escape");
    for (anchor, head, expected) in [(0, 0, 6..8), (4, 4, 3..5), (5, 3, 0..2)] {
        select(&o, &mut v, &[(anchor, head)]);
        v.simulate_keystrokes("cmd-shift-g");
        assert_eq!(state(&o, &v).1.range(), expected);
    }
}

fn closed_bar_zero_width_navigation(cx: &mut TestAppContext, pattern: &str, positions: &[usize]) {
    let (_t, o, mut v) = setup(cx, b"aa\nbb\ncc");
    open(&mut v);
    o.update(&mut v, |s, _| s.find.as_mut().unwrap().options.regex = true);
    set_query(&mut v, pattern);
    v.simulate_keystrokes("escape");
    select(&o, &mut v, &[(0, 0)]);
    for &position in positions {
        v.simulate_keystrokes("cmd-g");
        assert_eq!(state(&o, &v).1, Selection::caret(position), "{pattern}");
        o.read_with(&v, |s, _| assert!(!s.find_open() && s.editor_focused()));
    }
}

#[gpui::test]
fn closed_bar_find_next_advances_and_wraps_line_starts(cx: &mut TestAppContext) {
    closed_bar_zero_width_navigation(cx, "^", &[3, 6, 0]);
}

#[gpui::test]
fn closed_bar_find_next_advances_and_wraps_line_ends(cx: &mut TestAppContext) {
    closed_bar_zero_width_navigation(cx, "$", &[2, 5, 8, 2]);
}

#[gpui::test]
fn closed_bar_find_next_advances_and_wraps_word_boundaries(cx: &mut TestAppContext) {
    closed_bar_zero_width_navigation(cx, "\\b", &[2, 3, 5, 6, 8, 0]);
}

#[gpui::test]
fn cmd_g_with_the_bar_closed_uses_the_last_query(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa aa");
    open(&mut v);
    // Escape retains a selected match; the next closed-bar search starts at its end.
    v.simulate_keystrokes("enter shift-enter escape cmd-g");
    assert_eq!(state(&o, &v).1.range(), 3..5);
    v.simulate_keystrokes("cmd-g");
    assert_eq!(state(&o, &v).1.range(), 6..8);
    v.simulate_keystrokes("cmd-shift-g");
    assert_eq!(state(&o, &v).1.range(), 3..5);
    o.read_with(&v, |s, _| assert!(!s.find_open() && s.editor_focused()));
}
#[gpui::test]
fn fresh_find_navigation_uses_marks_without_engine_calls(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa aa");
    open(&mut v);
    let before = tempest_text::search_calls::count();
    for (key, expected) in [("cmd-g", 3..5), ("cmd-shift-g", 0..2), ("enter", 3..5)] {
        v.simulate_keystrokes(key);
        assert_eq!(state(&o, &v).1.range(), expected);
    }
    assert_eq!(tempest_text::search_calls::count() - before, 0);
}

#[gpui::test]
fn find_navigation_hides_tooltips_and_diagnostic_hover(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa");
    open(&mut v);
    for (key, expected) in [("cmd-g", 3..5), ("cmd-shift-g", 0..2), ("enter", 3..5)] {
        o.update(&mut v, |s, cx| {
            s.tooltips = crate::tooltip::TooltipHost::new(0.);
            cx.notify();
        });
        v.run_until_parked();
        o.update(&mut v, |s, cx| {
            s.hover_tooltip(Some("toolbar-settings"), cx)
        });
        v.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        v.run_until_parked();
        o.update(&mut v, |s, _| {
            s.diagnostic_hover.point(
                Some(crate::state::diagnostics::Target {
                    document: 1,
                    version: 0,
                    diagnostic: crate::state::diagnostics::Diagnostic {
                        server: tempest_lsp::lifecycle::ServerId(1),
                        range: 0..1,
                        severity: crate::state::diagnostics::Severity::Error,
                        unnecessary: false,
                        deprecated: false,
                        source: None,
                        code: None,
                        message: "test error".into(),
                    },
                    related: vec![],
                    bounds: Default::default(),
                }),
                false,
                0,
            );
            s.diagnostic_hover.tick(1, 0, 0);
            assert!(s.tooltip_visible());
            assert!(s.diagnostic_hover_visible());
        });
        v.simulate_keystrokes(key);
        assert_eq!(state(&o, &v).1.range(), expected);
        o.read_with(&v, |s, _| {
            assert!(!s.tooltip_visible(), "{key} must hide the tooltip");
            assert!(
                !s.diagnostic_hover_visible(),
                "{key} must hide the diagnostic hover"
            );
        });
    }
}

fn find_selection_notifications() -> usize {
    crate::find::FIND_SELECTION_NOTIFICATIONS.with(std::cell::Cell::get)
}

#[gpui::test]
fn find_next_notifies_platform_text_input(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa aa");
    open(&mut v);
    let before = find_selection_notifications();
    v.dispatch_action(crate::actions::FindNext);
    assert_eq!(state(&o, &v).1.range(), 3..5);
    assert_eq!(find_selection_notifications() - before, 1);
}

#[gpui::test]
fn find_previous_notifies_platform_text_input(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa aa");
    open(&mut v);
    let before = find_selection_notifications();
    v.dispatch_action(crate::actions::FindPrevious);
    assert_eq!(state(&o, &v).1.range(), 6..8);
    assert_eq!(find_selection_notifications() - before, 1);
}

#[gpui::test]
fn enter_in_find_field_notifies_platform_text_input(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa aa");
    open(&mut v);
    let before = find_selection_notifications();
    v.simulate_keystrokes("enter");
    assert_eq!(state(&o, &v).1.range(), 3..5);
    o.read_with(&v, |s, _| assert!(s.find_focused()));
    assert_eq!(find_selection_notifications() - before, 1);
}

#[gpui::test]
fn closed_bar_cmd_g_notifies_platform_text_input(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa aa");
    open(&mut v);
    v.simulate_keystrokes("escape");
    let before = find_selection_notifications();
    v.simulate_keystrokes("cmd-g");
    assert_eq!(state(&o, &v).1.range(), 0..2);
    o.read_with(&v, |s, _| assert!(!s.find_open() && s.editor_focused()));
    assert_eq!(find_selection_notifications() - before, 1);
}

#[gpui::test]
fn select_all_matches_notifies_platform_text_input(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa aa");
    open(&mut v);
    let before = find_selection_notifications();
    v.dispatch_action(crate::actions::SelectAllMatches);
    assert_eq!(
        selections(&o, &v).selections,
        vec![
            Selection { anchor: 0, head: 2 },
            Selection { anchor: 3, head: 5 },
            Selection { anchor: 6, head: 8 },
        ]
    );
    assert_eq!(find_selection_notifications() - before, 1);
}

#[gpui::test]
fn replace_one_notifies_platform_text_input(cx: &mut TestAppContext) {
    for (text, expected, range) in [("aa aa", "z aa", 2..4), ("aa", "z", 1..1)] {
        let (_t, o, mut v) = setup(cx, text.as_bytes());
        v.simulate_keystrokes("alt-cmd-f tab");
        v.simulate_input("z");
        v.run_until_parked();
        let before = find_selection_notifications();
        v.dispatch_action(crate::actions::ReplaceOne);
        assert_eq!(state(&o, &v).0, expected);
        assert_eq!(state(&o, &v).1.range(), range);
        assert_eq!(find_selection_notifications() - before, 1, "{text}");
    }
}

#[gpui::test]
fn cmd_g_without_a_query_opens_the_bar(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa");
    v.simulate_keystrokes("cmd-g");
    o.read_with(&v, |s, _| assert!(s.find_open() && s.find_focused()));
}
#[gpui::test]
fn find_next_before_results_arrive_still_lands_on_the_next_match(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa aa");
    let (release, ready) = hold_find(&o, &mut v);
    v.simulate_keystrokes("cmd-f enter");
    assert_eq!(state(&o, &v).1.range(), 3..5);
    assert!(ready.get());
    release.send(()).unwrap();
    v.run_until_parked();
    assert_eq!(state(&o, &v).1.range(), 3..5);
}
#[gpui::test]
fn find_next_runs_a_pending_syntax_command_first(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa");
    open(&mut v);
    let held = hold_syntax(&o, &mut v);
    o.update(&mut v, |s, cx| {
        assert!(s.defer_syntax_command(crate::state::actions::ActionId::ToggleComment, cx))
    });
    v.simulate_keystrokes("enter");
    assert_eq!(state(&o, &v).0, "// aa aa");
    assert_eq!(state(&o, &v).1.range(), 6..8);
    drop(held);
}
#[gpui::test]
fn find_next_collapses_three_carets_to_the_match(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa aa");
    select(&o, &mut v, &[(0, 0), (3, 3), (6, 6)]);
    open(&mut v);
    v.simulate_keystrokes("enter");
    assert_eq!(
        selections(&o, &v),
        SelectionSet {
            selections: vec![Selection { anchor: 3, head: 5 }]
        }
    );
}
#[gpui::test]
fn find_next_adds_no_back_forward_entry(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa aa");
    open(&mut v);
    v.simulate_keystrokes("enter enter shift-enter");
    o.read_with(&v, |s, _| {
        assert!(
            s.history
                .target(crate::state::navigation::Direction::Back)
                .is_none()
        );
        assert!(
            s.history
                .target(crate::state::navigation::Direction::Forward)
                .is_none()
        );
    });
}
#[gpui::test]
fn escape_after_typing_selects_the_current_match(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa bb bb");
    open(&mut v);
    set_query(&mut v, "bb");
    v.simulate_keystrokes("escape");
    assert_eq!(state(&o, &v).1.range(), 3..5);
    o.read_with(&v, |s, _| assert!(!s.find_open() && s.editor_focused()));
}
#[gpui::test]
fn escape_before_results_arrive_selects_the_match_for_the_typed_query(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa bb bb");
    open(&mut v);
    let (release, ready) = hold_find(&o, &mut v);
    v.simulate_keystrokes("cmd-a b b escape");
    assert_eq!(state(&o, &v).1.range(), 3..5);
    assert!(ready.get());
    release.send(()).unwrap();
    v.run_until_parked();
    assert_eq!(state(&o, &v).1.range(), 3..5);
}
#[gpui::test]
fn escape_without_typing_or_navigating_keeps_the_selections(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa aa");
    select(&o, &mut v, &[(0, 2), (3, 5), (6, 8)]);
    let before = selections(&o, &v);
    open(&mut v);
    v.simulate_keystrokes("escape");
    assert_eq!(selections(&o, &v), before);
}
fn beyond_limit(cx: &mut TestAppContext, paint: bool) {
    let (_t, o, mut v) = setup(cx, "a\n".repeat(20_002).as_bytes());
    open(&mut v);
    o.update(&mut v, |s, _| {
        let d = s
            .documents
            .active
            .and_then(|id| s.documents.get_mut(id))
            .unwrap();
        d.find.current = Some(39_998..39_999);
        d.find.anchor = 39_998;
    });
    v.simulate_keystrokes("enter");
    assert_eq!(state(&o, &v).1.range(), 40_000..40_001);
    assert_eq!(matches(&o, &v).len(), 20_000);
    assert_eq!(counter(&o, &v), "20000+");
    if paint {
        assert!(!matches(&o, &v).contains(&(40_000..40_001)));
        assert_eq!(find_fills(&mut v).1, 1);
    }
}
#[gpui::test]
fn find_next_past_the_limit_reaches_a_match_beyond_the_list(cx: &mut TestAppContext) {
    beyond_limit(cx, false);
}
#[gpui::test]
fn current_match_beyond_the_limit_is_still_painted_as_current(cx: &mut TestAppContext) {
    beyond_limit(cx, true);
}
#[gpui::test]
fn find_next_in_a_read_only_document_selects_the_match(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa");
    o.update(&mut v, |s, _| {
        s.documents
            .active
            .and_then(|id| s.documents.get_mut(id))
            .unwrap()
            .read_only_reason = Some("locked".into())
    });
    open(&mut v);
    v.simulate_keystrokes("enter");
    assert_eq!(state(&o, &v).1.range(), 3..5);
    assert_eq!(state(&o, &v).0, "aa aa");
}
#[gpui::test]
fn zero_length_match_places_a_caret(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa\nbb");
    open(&mut v);
    o.update(&mut v, |s, _| s.find.as_mut().unwrap().options.regex = true);
    set_query(&mut v, "^");
    v.simulate_keystrokes("enter");
    assert_eq!(state(&o, &v).1, Selection::caret(3));
}
#[gpui::test]
fn navigation_never_lands_inside_a_grapheme_cluster(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, "e\u{301} e".as_bytes());
    open(&mut v);
    set_query(&mut v, "e");
    for key in ["enter", "shift-enter"] {
        v.simulate_keystrokes(key);
        assert_eq!(state(&o, &v).1.range(), 4..5);
    }
}

#[gpui::test]
fn match_case_narrows_the_matches(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"word Word WORD");
    open(&mut v);
    assert_eq!(matches(&o, &v).len(), 3);
    v.simulate_keystrokes("alt-cmd-c");
    v.run_until_parked();
    assert_eq!(matches(&o, &v), [0..4]);
}
#[gpui::test]
fn whole_word_narrows_the_matches(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"word words sword");
    open(&mut v);
    assert_eq!(matches(&o, &v).len(), 3);
    v.simulate_keystrokes("alt-cmd-w");
    v.run_until_parked();
    assert_eq!(matches(&o, &v), [0..4]);
}
#[gpui::test]
fn regex_toggle_treats_the_query_as_a_pattern(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"cat cut c.t");
    open(&mut v);
    set_query(&mut v, "c.t");
    assert_eq!(matches(&o, &v), [8..11]);
    v.simulate_keystrokes("alt-cmd-r");
    v.run_until_parked();
    assert_eq!(matches(&o, &v), [0..3, 4..7, 8..11]);
}
fn toggle_is_on(v: &mut VisualTestContext, id: &'static str) -> bool {
    let bounds = v.debug_bounds(id).unwrap();
    v.update(|w, cx| {
        let a = cx.global::<ThemeAdapter>();
        let quads = w.painted_quads();
        let bounds = bounds.scale(w.scale_factor());
        quads
            .iter()
            .any(|q| q.bounds == bounds && q.background == color(a.theme.color.fill_active).into())
            && quads.iter().any(|q| {
                q.bounds == bounds
                    && q.border_color == color(a.theme.color.border_strong)
                    && q.border_widths.top
                        == length(a.scales.border.hairline).scale(w.scale_factor())
            })
    })
}
#[gpui::test]
fn toggle_by_key_and_by_click_agree(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"word Word words");
    open(&mut v);
    for (key, id) in [
        ("alt-cmd-c", "find-case"),
        ("alt-cmd-w", "find-word"),
        ("alt-cmd-r", "find-regex"),
    ] {
        assert!(!toggle_is_on(&mut v, id));
        v.simulate_keystrokes(key);
        v.run_until_parked();
        assert!(toggle_is_on(&mut v, id));
        let by_key = o.read_with(&v, |s, _| s.find.as_ref().unwrap().options);
        let bounds = v.debug_bounds(id).unwrap();
        v.simulate_click(bounds.center(), Modifiers::default());
        v.run_until_parked();
        assert!(!toggle_is_on(&mut v, id));
        v.simulate_click(bounds.center(), Modifiers::default());
        v.run_until_parked();
        assert_eq!(
            o.read_with(&v, |s, _| s.find.as_ref().unwrap().options),
            by_key
        );
        assert!(toggle_is_on(&mut v, id));
    }
}
#[gpui::test]
fn only_the_case_chord_requires_find_focus_while_the_bar_is_open(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"word Word words");
    open(&mut v);
    v.update(|w, app| o.update(app, |s, cx| s.focus_editor(w, cx)));
    v.run_until_parked();
    v.simulate_keystrokes("alt-cmd-c alt-cmd-w alt-cmd-r");
    v.run_until_parked();
    o.read_with(&v, |s, _| {
        let options = s.find.as_ref().unwrap().options;
        assert!(!options.case_sensitive && options.whole_word && options.regex);
        assert!(s.editor_focused());
    });
    assert_eq!(matches(&o, &v), [0..4, 5..9]);
}
#[gpui::test]
fn toggles_are_disabled_with_the_bar_closed(cx: &mut TestAppContext) {
    use crate::state::actions::ActionId;
    let (_t, o, mut v) = setup(cx, b"word");
    open(&mut v);
    v.simulate_keystrokes("escape");
    v.run_until_parked();
    for id in [
        ActionId::ToggleFindCaseSensitive,
        ActionId::ToggleFindWholeWord,
        ActionId::ToggleFindRegex,
    ] {
        o.read_with(&v, |s, _| {
            assert!(!id.spec().enabled(&s.action_context(), true))
        });
    }
    v.simulate_keystrokes("alt-cmd-c alt-cmd-w alt-cmd-r");
    o.read_with(&v, |s, _| {
        assert_eq!(s.find.as_ref().unwrap().options, Default::default())
    });
}
#[gpui::test]
fn invalid_fields_use_the_focus_ring_only_while_focused(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"word word");
    open(&mut v);
    v.simulate_keystrokes("alt-cmd-f alt-cmd-r");
    set_query(&mut v, "[");
    for appearance in [Appearance::Dark, Appearance::Light] {
        v.update(|_, app| app.set_global(ThemeAdapter::new(appearance)));
        v.run_until_parked();
        for focused in [Some(Field::Find), Some(Field::Replace), None] {
            if let Some(field) = focused {
                let selector = if field == Field::Find {
                    "find-field"
                } else {
                    "replace-field"
                };
                let bounds = v.debug_bounds(selector).unwrap();
                v.simulate_click(
                    bounds.origin + point(length(10.), length(10.)),
                    Modifiers::default(),
                );
            } else {
                v.update(|w, app| {
                    o.update(app, |s, cx| s.focus_editor(w, cx));
                });
            }
            v.run_until_parked();
            o.read_with(&v, |s, _| {
                assert!(matches!(
                    s.find.as_ref().unwrap().counter,
                    crate::state::find::Counter::Invalid(_)
                ));
                assert_eq!(s.find_focused(), focused.is_some());
            });
            for (field, selector) in [
                (Field::Find, "find-field"),
                (Field::Replace, "replace-field"),
            ] {
                let bounds = v.debug_bounds(selector).unwrap();
                v.update(|w, app| {
                    let a = app.global::<ThemeAdapter>();
                    let focused = focused == Some(field);
                    assert!(
                        w.painted_quads().iter().any(|q| {
                            q.bounds == bounds.scale(w.scale_factor())
                                && q.border_color
                                    == color(if focused {
                                        a.theme.color.focus_ring
                                    } else {
                                        a.theme.color.diag_error
                                    })
                                && q.border_widths.top
                                    == length(if focused {
                                        a.scales.border.focus
                                    } else {
                                        a.scales.border.hairline
                                    })
                                    .scale(w.scale_factor())
                        }),
                        "{appearance:?} {selector}: focused={focused}"
                    );
                });
            }
        }
    }
}
#[gpui::test]
fn invalid_pattern_shows_its_message_and_no_highlights(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"word word");
    open(&mut v);
    v.simulate_keystrokes("alt-cmd-r");
    set_query(&mut v, "[");
    o.read_with(&v, |s, _| assert!(matches!(&s.find.as_ref().unwrap().counter, crate::state::find::Counter::Invalid(message) if !message.is_empty() && !message.contains('\n'))));
    assert!(matches(&o, &v).is_empty());
    assert_eq!(find_fills(&mut v), (0, 0));
    o.read_with(&v, |s, cx| {
        let a = cx.global::<ThemeAdapter>();
        for previous in [true, false] {
            let mut button =
                crate::find::find_navigation_button(previous, &s.find.as_ref().unwrap().counter, a);
            assert_eq!(
                button.style().text.color,
                Some(color(a.theme.color.text_disabled))
            );
        }
    });
}
#[gpui::test]
fn lookaround_pattern_says_it_is_not_supported(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"word");
    open(&mut v);
    v.simulate_keystrokes("alt-cmd-r");
    set_query(&mut v, "(?=word)");
    assert_eq!(counter(&o, &v), "Look-around is not supported");
    assert!(matches(&o, &v).is_empty());
}
#[gpui::test]
fn enter_with_an_invalid_pattern_changes_nothing(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"word word");
    open(&mut v);
    v.simulate_keystrokes("alt-cmd-r");
    set_query(&mut v, "[");
    let before = (state(&o, &v), selections(&o, &v));
    v.simulate_keystrokes("enter shift-enter cmd-g");
    assert_eq!((state(&o, &v), selections(&o, &v)), before);
}
#[gpui::test]
fn fixing_the_pattern_restores_the_matches(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"word word");
    open(&mut v);
    v.simulate_keystrokes("alt-cmd-r");
    set_query(&mut v, "[");
    set_query(&mut v, "w.rd");
    assert_eq!(matches(&o, &v), [0..4, 5..9]);
    assert_eq!(counter(&o, &v), "1 of 2");
}
#[gpui::test]
fn seed_is_escaped_when_regex_is_on(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"c.t cat");
    open(&mut v);
    v.simulate_keystrokes("alt-cmd-r");
    select(&o, &mut v, &[(0, 3)]);
    open(&mut v);
    assert_eq!(query(&o, &v), "c\\.t");
    assert_eq!(matches(&o, &v), [0..3]);
}
#[gpui::test]
fn toggle_state_survives_closing_and_reopening_the_bar(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"word");
    open(&mut v);
    v.simulate_keystrokes("alt-cmd-c alt-cmd-w alt-cmd-r escape");
    open(&mut v);
    o.read_with(&v, |s, _| {
        let options = s.find.as_ref().unwrap().options;
        assert!(options.case_sensitive && options.whole_word && options.regex);
    });
}
#[gpui::test]
fn toggle_tooltip_shows_the_effective_shortcut(cx: &mut TestAppContext) {
    use crate::state::{
        keymap::{Keymap, load},
        tooltip::Content,
    };
    let (_t, o, mut v) = setup(cx, b"word");
    open(&mut v);
    o.read_with(&v, |s, _| {
        assert_eq!(
            s.tooltips.content_for("find-case"),
            Some(Content::Text("Match Case (⌥⌘C)".into()))
        )
    });
    let keymap = load(
        &Keymap::default(),
        Some(r#"[{"key":"cmd-j","action":"ToggleFindCaseSensitive"}]"#),
    )
    .unwrap();
    v.update(|_, cx| crate::actions::install_keymap(Ok(keymap), |_| {}, cx));
    o.update(&mut v, |_, cx| cx.notify());
    v.run_until_parked();
    o.read_with(&v, |s, _| {
        assert_eq!(
            s.tooltips.content_for("find-case"),
            Some(Content::Text("Match Case (⌘J)".into()))
        )
    });
    v.simulate_keystrokes("cmd-j");
    v.run_until_parked();
    o.read_with(&v, |s, _| {
        assert!(s.find.as_ref().unwrap().options.case_sensitive)
    });
}
#[gpui::test]
fn regex_tooltip_states_the_limit(cx: &mut TestAppContext) {
    use crate::state::tooltip::Content;
    let (_t, o, mut v) = setup(cx, b"word");
    open(&mut v);
    o.read_with(&v, |s, _| {
        assert_eq!(
            s.tooltips.content_for("find-regex"),
            Some(Content::Text(
                "Use Regular Expression (⌥⌘R)\nNo look-around or backreferences".into()
            ))
        )
    });
}
#[gpui::test]
fn crlf_pair_typed_in_a_regex_query_finds_line_breaks(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"a\r\nb\r\nc");
    open(&mut v);
    v.simulate_keystrokes("alt-cmd-r");
    set_query(&mut v, "\\r\\n");
    assert_eq!(matches(&o, &v), [1..2, 3..4]);
}

fn scope(o: &Entity<Foundation>, v: &VisualTestContext) -> Vec<std::ops::Range<usize>> {
    o.read_with(v, |s, _| s.documents.active().unwrap().find.scope.clone())
}
fn scoped_query(
    o: &Entity<Foundation>,
    v: &mut VisualTestContext,
    ranges: &[(usize, usize)],
    text: &str,
) {
    select(o, v, ranges);
    open(v);
    set_query(v, text);
    v.simulate_keystrokes("alt-cmd-l");
    v.run_until_parked();
}
#[gpui::test]
fn find_in_selection_keeps_only_matches_inside_the_selection(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa aa");
    scoped_query(&o, &mut v, &[(3, 8)], "aa");
    assert_eq!(scope(&o, &v), [3..8]);
    assert_eq!(matches(&o, &v), [3..5, 6..8]);
    assert_eq!(counter(&o, &v), "1 of 2");
    v.simulate_keystrokes("enter enter");
    assert_eq!(state(&o, &v).1.range(), 3..5);
    assert!(toggle_is_on(&mut v, "find-scope"));
    let bounds = v.debug_bounds("find-scope").unwrap();
    v.simulate_click(bounds.center(), Modifiers::default());
    v.run_until_parked();
    assert!(scope(&o, &v).is_empty());
    assert_eq!(matches(&o, &v), [0..2, 3..5, 6..8]);
}
#[gpui::test]
fn scope_from_three_selections_searches_all_three(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa aa aa aa");
    scoped_query(&o, &mut v, &[(6, 8), (0, 2), (12, 14)], "aa");
    assert_eq!(scope(&o, &v), [0..2, 6..8, 12..14]);
    assert_eq!(matches(&o, &v), [0..2, 6..8, 12..14]);
}
#[gpui::test]
fn toggle_without_a_selection_is_disabled(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa");
    open(&mut v);
    v.update(|w, app| o.update(app, |s, cx| s.focus_editor(w, cx)));
    v.run_until_parked();
    o.read_with(&v, |s, _| {
        assert!(
            !crate::state::actions::ActionId::ToggleFindInSelection
                .spec()
                .enabled(&s.action_context(), true)
        )
    });
    v.simulate_keystrokes("alt-cmd-l");
    let bounds = v.debug_bounds("find-scope").unwrap();
    v.simulate_click(bounds.center(), Modifiers::default());
    v.run_until_parked();
    assert!(scope(&o, &v).is_empty());
    assert!(!toggle_is_on(&mut v, "find-scope"));
}
#[gpui::test]
fn find_in_selection_stays_disabled_while_the_seeded_query_is_selected(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"word word");
    open(&mut v);
    o.read_with(&v, |s, _| {
        assert!(s.find_focused());
        assert_eq!(
            s.find.as_ref().unwrap().query.selections.selections[0].range(),
            0..4
        );
        let context = s.action_context();
        assert!(context.has_selection);
        assert!(!context.document_has_selection);
        assert!(
            !crate::state::actions::ActionId::ToggleFindInSelection
                .spec()
                .enabled(&context, true)
        );
    });
    v.simulate_keystrokes("alt-cmd-l");
    assert!(scope(&o, &v).is_empty());
}
#[gpui::test]
fn scope_stays_after_navigation_collapses_the_selection(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa\nbb\ncc");
    scoped_query(&o, &mut v, &[(0, 5)], "^");
    v.simulate_keystrokes("alt-cmd-r enter");
    v.run_until_parked();
    assert_eq!(state(&o, &v).1, Selection::caret(3));
    assert_eq!(scope(&o, &v), [0..5]);
    o.read_with(&v, |s, _| {
        let c = s.action_context();
        assert!(!c.document_has_selection && c.find_scoped);
        assert!(
            crate::state::actions::ActionId::ToggleFindInSelection
                .spec()
                .enabled(&c, true)
        );
    });
    v.simulate_keystrokes("alt-cmd-l");
    v.run_until_parked();
    assert!(scope(&o, &v).is_empty());
}
#[gpui::test]
fn scope_follows_text_inserted_above_it(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"zz\naa aa\naa");
    scoped_query(&o, &mut v, &[(3, 8)], "aa");
    v.update(|w, app| o.update(app, |s, cx| s.focus_editor(w, cx)));
    select(&o, &mut v, &[(0, 0)]);
    v.run_until_parked();
    v.simulate_input("x\n");
    v.run_until_parked();
    assert_eq!(scope(&o, &v), [5..10]);
    assert_eq!(matches(&o, &v), [5..7, 8..10]);
}
#[gpui::test]
fn scope_is_cleared_when_the_bar_closes(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa aa");
    scoped_query(&o, &mut v, &[(0, 5)], "aa");
    v.simulate_keystrokes("escape");
    assert!(scope(&o, &v).is_empty());
    o.read_with(&v, |s, _| assert!(!s.find.as_ref().unwrap().in_selection));
    open(&mut v);
    assert_eq!(matches(&o, &v), [0..2, 3..5, 6..8]);
}
#[gpui::test]
fn scope_is_cleared_on_a_tab_switch(cx: &mut TestAppContext) {
    let (t, o, mut v) = setup(cx, b"aa aa aa");
    scoped_query(&o, &mut v, &[(0, 5)], "aa");
    let old = o.read_with(&v, |s, _| s.documents.active.unwrap());
    let path = t.path().join("b.ts");
    std::fs::write(&path, "aa aa aa aa").unwrap();
    o.update(&mut v, |s, cx| s.open_document(path, cx));
    v.run_until_parked();
    assert!(scope(&o, &v).is_empty());
    assert_eq!(matches(&o, &v).len(), 4);
    o.read_with(&v, |s, _| {
        assert!(!s.find.as_ref().unwrap().in_selection);
        assert!(s.documents.get(old).unwrap().find.scope.is_empty());
    });
    v.update(|w, app| o.update(app, |s, cx| s.switch_document(old, w, cx)));
    v.run_until_parked();
    assert_eq!(matches(&o, &v).len(), 3);
}
#[gpui::test]
fn match_straddling_the_scope_edge_is_not_a_match(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aaa aaa aaa");
    scoped_query(&o, &mut v, &[(1, 10)], "aaa");
    assert_eq!(matches(&o, &v), [4..7]);
}
#[gpui::test]
fn scope_ranges_paint_the_scope_token(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa\nbb\naa");
    scoped_query(&o, &mut v, &[(0, 5)], "aa");
    for appearance in [Appearance::Dark, Appearance::Light] {
        v.update(|_, app| app.set_global(ThemeAdapter::new(appearance)));
        o.update(&mut v, |_, cx| cx.notify());
        v.run_until_parked();
        v.update(|w, cx| {
            let c = &cx.global::<ThemeAdapter>().theme.color;
            let quads = w.painted_quads();
            let scopes: Vec<_> = quads
                .iter()
                .filter(|q| q.background == color(c.editor_find_scope).into())
                .collect();
            assert_eq!(scopes.len(), 2, "{appearance:?}");
            let current = quads
                .iter()
                .find(|q| q.background == color(c.editor_find_match_current).into())
                .unwrap();
            assert!(scopes.iter().all(|q| q.order < current.order));
            assert_eq!(scopes[0].bounds.origin.x, current.bounds.origin.x);
            assert!(scopes[0].bounds.size.width > current.bounds.size.width);
        });
    }
}
#[gpui::test]
fn scope_tint_covers_blank_lines_inside_the_scope(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa\n\nbb\naa");
    scoped_query(&o, &mut v, &[(0, 6)], "aa");
    v.update(|w, cx| {
        let c = &cx.global::<ThemeAdapter>().theme.color;
        let quads: Vec<_> = w
            .painted_quads()
            .into_iter()
            .filter(|q| q.background == color(c.editor_find_scope).into())
            .collect();
        assert_eq!(quads.len(), 3);
        assert_eq!(quads[0].bounds.size.width, quads[1].bounds.size.width);
        assert_eq!(
            quads[1].bounds.origin.y,
            quads[0].bounds.origin.y + quads[0].bounds.size.height
        );
        assert!(quads[1].bounds.size.width > quads[2].bounds.size.width);
    });
    set_query(&mut v, "");
    assert_eq!(scope(&o, &v), [0..6]);
    set_query(&mut v, "aa");
    assert_eq!(matches(&o, &v), [0..2]);
}

#[gpui::test]
fn select_all_matches_makes_one_selection_per_match(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa aa");
    open(&mut v);
    v.simulate_keystrokes("alt-enter");
    assert_eq!(
        selections(&o, &v).selections,
        vec![
            Selection { anchor: 0, head: 2 },
            Selection { anchor: 3, head: 5 },
            Selection { anchor: 6, head: 8 }
        ]
    );
    o.read_with(&v, |s, _| {
        assert_eq!(s.documents.active().unwrap().version, 0);
        assert!(!s.documents.active().unwrap().history.can_undo());
    });
}
#[gpui::test]
fn current_match_becomes_the_primary_selection(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa aa");
    select(&o, &mut v, &[(3, 3)]);
    open(&mut v);
    v.simulate_keystrokes("alt-enter");
    assert_eq!(
        selections(&o, &v).selections,
        vec![
            Selection { anchor: 3, head: 5 },
            Selection { anchor: 0, head: 2 },
            Selection { anchor: 6, head: 8 }
        ]
    );
}
#[gpui::test]
fn select_all_matches_closes_the_bar_and_focuses_the_editor(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa");
    open(&mut v);
    v.simulate_keystrokes("alt-enter");
    o.read_with(&v, |s, _| {
        assert!(!s.find_open() && s.editor_focused() && s.text_target().is_none())
    });
    assert!(v.debug_bounds("find-bar").is_none());
    v.simulate_input("b");
    assert_eq!(state(&o, &v).0, "b b");
}
#[gpui::test]
fn select_all_matches_at_the_cap_reports_it_and_keeps_the_current_match_primary(
    cx: &mut TestAppContext,
) {
    let (_t, o, mut v) = setup(cx, "x ".repeat(20_010).as_bytes());
    select(&o, &mut v, &[(40_014, 40_014)]);
    open(&mut v);
    assert_eq!(counter(&o, &v), "20000+");
    v.simulate_keystrokes("alt-enter");
    let mut expected = vec![Selection {
        anchor: 40_014,
        head: 40_015,
    }];
    expected.extend((0..997).map(|i| Selection {
        anchor: i * 2,
        head: i * 2 + 1,
    }));
    expected.extend([
        Selection {
            anchor: 40_016,
            head: 40_017,
        },
        Selection {
            anchor: 40_018,
            head: 40_019,
        },
    ]);
    assert_eq!(expected.len(), SelectionSet::MAX);
    assert_eq!(selections(&o, &v).selections, expected);
    o.read_with(&v, |s, _| assert!(s.input.selection_cap.is_some()));
    assert!(v.debug_bounds("selection-cap-note").is_some());
}
#[gpui::test]
fn select_all_matches_before_results_arrive_selects_them_all(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa aa");
    let (release, ready) = hold_find(&o, &mut v);
    v.simulate_keystrokes("cmd-f alt-enter");
    assert_eq!(selections(&o, &v).selections.len(), 3);
    assert!(ready.get());
    release.send(()).unwrap();
    v.run_until_parked();
    assert_eq!(selections(&o, &v).selections.len(), 3);
    o.read_with(&v, |s, _| assert!(!s.find_open()));
}
#[gpui::test]
fn select_all_matches_runs_a_pending_syntax_command_first(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa");
    open(&mut v);
    let held = hold_syntax(&o, &mut v);
    o.update(&mut v, |s, cx| {
        assert!(s.defer_syntax_command(crate::state::actions::ActionId::ToggleComment, cx))
    });
    v.simulate_keystrokes("alt-enter");
    assert_eq!(state(&o, &v).0, "// aa aa");
    assert_eq!(
        selections(&o, &v).selections,
        vec![
            Selection { anchor: 3, head: 5 },
            Selection { anchor: 6, head: 8 }
        ]
    );
    drop(held);
}
#[gpui::test]
fn select_all_matches_honours_the_scope(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa aa");
    scoped_query(&o, &mut v, &[(0, 5)], "aa");
    v.simulate_keystrokes("alt-enter");
    assert_eq!(
        selections(&o, &v).selections,
        vec![
            Selection { anchor: 0, head: 2 },
            Selection { anchor: 3, head: 5 }
        ]
    );
    assert!(scope(&o, &v).is_empty());
}
#[gpui::test]
fn typing_after_select_all_matches_replaces_every_match_in_one_undo_step(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa aa");
    open(&mut v);
    v.simulate_keystrokes("alt-enter");
    let before = selections(&o, &v);
    v.simulate_input("z");
    assert_eq!(state(&o, &v).0, "z z z");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&o, &v).0, "aa aa aa");
    assert_eq!(selections(&o, &v), before);
    o.read_with(&v, |s, _| {
        assert!(!s.documents.active().unwrap().history.can_undo())
    });
}
#[gpui::test]
fn telex_commit_after_select_all_matches_lands_at_every_match(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa aa");
    open(&mut v);
    v.simulate_keystrokes("alt-enter");
    v.simulate_input("t");
    assert_eq!(state(&o, &v).0, "t t t");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&o, &v).0, "aa aa aa");
    v.update(|w, app| {
        o.update(app, |s, cx| {
            s.replace_and_mark_text_in_range(None, "tiế", None, w, cx);
            assert_eq!(s.visible_snapshot().unwrap().0.serialize(), "tiế aa aa");
            assert_eq!(
                s.documents
                    .active()
                    .unwrap()
                    .buffer
                    .as_ref()
                    .unwrap()
                    .serialize(),
                "aa aa aa"
            );
            assert!(s.marked_text_range(w, cx).is_some());
        })
    });
    v.simulate_keystrokes("t->tiếng");
    assert_eq!(state(&o, &v).0, "tiếng tiếng tiếng");
    assert_eq!(selections(&o, &v).selections.len(), 3);
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&o, &v).0, "aa aa aa");
}
#[gpui::test]
fn backspace_reconstruction_after_select_all_matches_yields_tiếng_at_every_match(
    cx: &mut TestAppContext,
) {
    let (_t, o, mut v) = setup(cx, b"aa\naa\naa");
    open(&mut v);
    v.simulate_keystrokes("alt-enter t i e backspace");
    v.simulate_input("ê");
    v.simulate_keystrokes("n backspace backspace e->ến g space");
    assert_eq!(state(&o, &v).0, "tiếng \ntiếng \ntiếng ");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&o, &v).0, "t\nt\nt");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&o, &v).0, "aa\naa\naa");
}
#[gpui::test]
fn select_all_matches_in_a_read_only_document_selects_and_edits_nothing(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa aa");
    o.update(&mut v, |s, cx| {
        s.documents
            .active
            .and_then(|id| s.documents.get_mut(id))
            .unwrap()
            .read_only_reason = Some("locked".into());
        cx.notify();
    });
    open(&mut v);
    v.simulate_keystrokes("alt-enter");
    assert_eq!(selections(&o, &v).selections.len(), 3);
    let before = selections(&o, &v);
    v.simulate_input("z");
    v.simulate_keystrokes("backspace");
    assert_eq!(state(&o, &v).0, "aa aa aa");
    assert_eq!(selections(&o, &v), before);
}
#[gpui::test]
fn zero_length_matches_become_carets(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa\nbb\n");
    open(&mut v);
    v.simulate_keystrokes("alt-cmd-r");
    set_query(&mut v, "^");
    v.simulate_keystrokes("alt-enter");
    assert_eq!(
        selections(&o, &v).selections,
        vec![
            Selection::caret(0),
            Selection::caret(3),
            Selection::caret(6)
        ]
    );
}
#[gpui::test]
fn select_all_matches_with_regex_selects_whole_matches(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abb ab a");
    open(&mut v);
    v.simulate_keystrokes("alt-cmd-r");
    set_query(&mut v, "(a)(b+)");
    v.simulate_keystrokes("alt-enter");
    assert_eq!(
        selections(&o, &v).selections,
        vec![
            Selection { anchor: 0, head: 3 },
            Selection { anchor: 4, head: 6 }
        ]
    );
}
#[gpui::test]
fn select_all_occurrences_with_the_bar_open_ignores_the_find_query(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa xx aa xx");
    open(&mut v);
    set_query(&mut v, "xx");
    v.update(|w, app| o.update(app, |s, cx| s.focus_editor(w, cx)));
    select(&o, &mut v, &[(6, 8)]);
    v.run_until_parked();
    v.simulate_keystrokes("shift-cmd-l");
    assert_eq!(
        selections(&o, &v).selections,
        vec![
            Selection { anchor: 0, head: 2 },
            Selection { anchor: 6, head: 8 }
        ]
    );
    o.read_with(&v, |s, _| assert!(s.find_open()));
    assert_eq!(query(&o, &v), "xx");
}
#[gpui::test]
fn select_all_matches_without_matches_changes_nothing(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa");
    open(&mut v);
    for text in ["zz", "["] {
        if text == "[" {
            v.simulate_keystrokes("alt-cmd-r");
        }
        set_query(&mut v, text);
        let before = (state(&o, &v), selections(&o, &v));
        v.simulate_keystrokes("alt-enter");
        assert_eq!((state(&o, &v), selections(&o, &v)), before);
        o.read_with(&v, |s, _| assert!(s.find_open() && s.find_focused()));
    }
}

#[gpui::test]
fn counter_at_exactly_the_limit_shows_no_plus(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, "a ".repeat(20_000).as_bytes());
    open(&mut v);
    set_query(&mut v, "a");
    assert_eq!(matches(&o, &v).len(), 20_000);
    assert_eq!(counter(&o, &v), "1 of 20000");
    v.simulate_keystrokes("shift-enter");
    assert_eq!(counter(&o, &v), "20000 of 20000");
}
#[gpui::test]
fn find_in_selection_ignores_carets_mixed_with_selections(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa aa");
    scoped_query(&o, &mut v, &[(0, 0), (3, 5)], "aa");
    assert_eq!(scope(&o, &v), [3..5]);
    assert_eq!(matches(&o, &v), [3..5]);
}
#[gpui::test]
fn changing_the_selection_after_setting_the_scope_keeps_the_scope(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa aa");
    scoped_query(&o, &mut v, &[(0, 5)], "aa");
    select(&o, &mut v, &[(6, 8)]);
    v.run_until_parked();
    assert_eq!(scope(&o, &v), [0..5]);
    assert_eq!(matches(&o, &v), [0..2, 3..5]);
}
#[gpui::test]
fn typing_at_three_carets_keeps_matches_on_their_text(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa aa");
    open(&mut v);
    set_query(&mut v, "aa");
    v.update(|w, app| o.update(app, |s, cx| s.focus_editor(w, cx)));
    select(&o, &mut v, &[(0, 0), (3, 3), (6, 6)]);
    v.run_until_parked();
    v.simulate_input("x");
    v.run_until_parked();
    assert_eq!(state(&o, &v).0, "xaa xaa xaa");
    assert_eq!(matches(&o, &v), [1..3, 5..7, 9..11]);
}
#[gpui::test]
fn typing_inside_matches_at_two_carets_splits_both(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa aa");
    open(&mut v);
    set_query(&mut v, "aa");
    v.update(|w, app| o.update(app, |s, cx| s.focus_editor(w, cx)));
    select(&o, &mut v, &[(1, 1), (4, 4)]);
    v.run_until_parked();
    let (release, _) = hold_find(&o, &mut v);
    v.simulate_input("x");
    v.run_until_parked();
    assert_eq!(state(&o, &v).0, "axa axa aa");
    // Before new results arrive, the edited marks are dropped and the third one shifts.
    assert_eq!(matches(&o, &v), [8..10]);
    release.send(()).unwrap();
    v.run_until_parked();
    assert_eq!(matches(&o, &v), [8..10]);
    assert_eq!(counter(&o, &v), "1 of 1");
}
#[gpui::test]
fn deleting_the_current_match_moves_current_to_the_next_one(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa bb aa");
    open(&mut v);
    set_query(&mut v, "aa");
    assert_eq!(counter(&o, &v), "1 of 2");
    v.update(|w, app| o.update(app, |s, cx| s.focus_editor(w, cx)));
    select(&o, &mut v, &[(0, 2)]);
    v.run_until_parked();
    let (release, _) = hold_find(&o, &mut v);
    v.simulate_keystrokes("backspace");
    v.run_until_parked();
    assert_eq!(state(&o, &v).0, " bb aa");
    assert_eq!(matches(&o, &v), [4..6]);
    release.send(()).unwrap();
    v.run_until_parked();
    assert_eq!(matches(&o, &v), [4..6]);
    assert_eq!(counter(&o, &v), "1 of 1");
    o.read_with(&v, |s, _| {
        assert_eq!(s.documents.active().unwrap().find.current, Some(4..6))
    });
}
#[gpui::test]
fn closing_the_active_tab_searches_the_remaining_document(cx: &mut TestAppContext) {
    let (t, o, mut v) = setup(cx, b"aa aa aa");
    let p = t.path().join("b.ts");
    std::fs::write(&p, "xx aa").unwrap();
    o.update(&mut v, |s, cx| s.open_document(p, cx));
    v.run_until_parked();
    open(&mut v);
    set_query(&mut v, "aa");
    assert_eq!(matches(&o, &v), [3..5]);
    v.update(|w, app| o.update(app, |s, cx| s.focus_editor(w, cx)));
    v.simulate_keystrokes("cmd-w");
    v.run_until_parked();
    o.read_with(&v, |s, _| assert!(s.find_open()));
    assert_eq!(matches(&o, &v), [0..2, 3..5, 6..8]);
    assert_eq!(counter(&o, &v), "1 of 3");
}
#[gpui::test]
fn case_insensitive_find_matches_vietnamese_capitals_in_the_document(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, "Trường trường TRƯỜNG truong".as_bytes());
    open(&mut v);
    set_query(&mut v, "trường");
    assert_eq!(matches(&o, &v).len(), 3);
    v.simulate_keystrokes("alt-cmd-c");
    v.run_until_parked();
    assert_eq!(matches(&o, &v).len(), 1);
}

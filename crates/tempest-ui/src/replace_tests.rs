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
fn fresh_replace_one_uses_marks_before_editing(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa");
    open(&mut v);
    replacement(&mut v, "X");
    let before = tempest_text::search_calls::replacements();
    v.simulate_keystrokes("enter");
    assert_eq!(state(&o, &v).0, "X aa");
    // The fresh current match needs no canonical rescan before replacement.
    assert_eq!(tempest_text::search_calls::replacements() - before, 0);
}

#[gpui::test]
fn replace_one_honours_an_overlapping_scoped_match(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aaa");
    select(&o, &mut v, &[(1, 3)]);
    open(&mut v);
    v.simulate_keystrokes("alt-cmd-l");
    v.run_until_parked();
    o.read_with(&v, |s, _| {
        assert_eq!(s.documents.active().unwrap().find.current, Some(1..3));
    });
    replacement(&mut v, "X");
    v.simulate_keystrokes("enter");
    assert_eq!(state(&o, &v).0, "aX");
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
fn replace_all_find_key_yields_to_user_overrides(cx: &mut TestAppContext) {
    use crate::state::keymap::{Keymap, load};

    let (_t, owner, mut v) = setup(cx, b"aa aa");
    v.update(|_, cx| {
        cx.clear_key_bindings();
        crate::actions::install_keymap(Ok(Keymap::default()), |_| {}, cx);
    });
    open(&mut v);
    replacement(&mut v, "X");
    let rebind = r#"[{"key":"cmd-j","action":"ReplaceAll"}]"#;
    let take_key = r#"[{"key":"alt-cmd-enter","action":"ToggleFindCaseSensitive"}]"#;
    for config in [
        r#"[{"key":"alt-cmd-enter","action":null}]"#,
        take_key,
        rebind,
    ] {
        let keymap = load(&Keymap::default(), Some(config)).unwrap();
        v.update(|_, cx| crate::actions::reload_keymap(Ok(keymap), cx).unwrap());
        v.simulate_keystrokes("alt-cmd-enter");
        v.run_until_parked();
        assert_eq!(state(&owner, &v).0, "aa aa", "{config}");
        if config == take_key {
            owner.read_with(&v, |s, _| {
                assert!(s.find.as_ref().unwrap().options.case_sensitive);
            });
        }
    }
    v.simulate_keystrokes("cmd-j");
    v.run_until_parked();
    assert_eq!(state(&owner, &v).0, "X X");
}

#[gpui::test]
fn replace_all_tooltip_shows_the_effective_find_key(cx: &mut TestAppContext) {
    use crate::state::{
        keymap::{Keymap, load},
        tooltip::Content,
    };

    let (_t, owner, mut v) = setup(cx, b"aa aa");
    v.update(|_, cx| {
        cx.clear_key_bindings();
        crate::actions::install_keymap(Ok(Keymap::default()), |_| {}, cx);
    });
    open(&mut v);
    let tooltip =
        |v: &VisualTestContext| owner.read_with(v, |s, _| s.tooltips.content_for("replace-all"));
    assert_eq!(tooltip(&v), Some(Content::Text("Replace All (⌥⌘⏎)".into())));
    for (config, expected) in [
        (r#"[{"key":"alt-cmd-enter","action":null}]"#, "Replace All"),
        (
            r#"[{"key":"cmd-j","action":"ReplaceAll"}]"#,
            "Replace All (⌘J)",
        ),
    ] {
        let keymap = load(&Keymap::default(), Some(config)).unwrap();
        v.update(|_, cx| crate::actions::reload_keymap(Ok(keymap), cx).unwrap());
        owner.update(&mut v, |_, cx| cx.notify());
        v.run_until_parked();
        assert_eq!(tooltip(&v), Some(Content::Text(expected.into())));
    }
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
fn invalid_replacement_marks_only_its_field_and_keeps_navigation_enabled(cx: &mut TestAppContext) {
    use crate::theme_adapter::{ThemeAdapter, color};
    use gpui::Styled;
    let (_t, o, mut v) = setup(cx, b"a a");
    open(&mut v);
    v.simulate_keystrokes("alt-cmd-r");
    text(&mut v, "(a)");
    replacement(&mut v, "$3");
    v.update(|w, app| o.update(app, |s, cx| s.focus_editor(w, cx)));
    v.run_until_parked();
    for (selector, invalid) in [("find-field", false), ("replace-field", true)] {
        let bounds = v.debug_bounds(selector).unwrap();
        v.update(|w, app| {
            let c = &app.global::<ThemeAdapter>().theme.color;
            assert!(
                w.painted_quads()
                    .iter()
                    .any(|q| q.bounds == bounds.scale(w.scale_factor())
                        && q.border_color
                            == color(if invalid {
                                c.diag_error
                            } else {
                                c.border_default
                            })),
                "{selector} border"
            );
        });
    }
    o.read_with(&v, |s, app| {
        let a = app.global::<ThemeAdapter>();
        let mut button =
            crate::find::find_navigation_button(false, &s.find.as_ref().unwrap().counter, a);
        assert_eq!(
            button.style().text.color,
            Some(color(a.theme.color.text_secondary)),
            "navigation ink"
        );
    });
    v.simulate_keystrokes("cmd-g");
    assert_eq!(state(&o, &v).1.range(), 2..3);
    assert_eq!(counter(&o, &v), "Unknown group $3 in the replacement");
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
fn editing_a_read_only_documents_find_field_keeps_save_disabled(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa");
    read_only(&o, &mut v);
    open(&mut v);
    o.read_with(&v, |s, _| {
        assert!(s.find_focused());
        let context = s.action_context();
        assert!(!ActionId::Save.spec().enabled(&context, true));
    });
    v.update(|_, app| app.write_to_clipboard(gpui::ClipboardItem::new_string("zz".into())));
    for (key, expected) in [
        ("cmd-v", "zz"),
        ("cmd-z", "aa"),
        ("cmd-shift-z", "zz"),
        ("cmd-a cmd-x", ""),
        ("cmd-z", "zz"),
    ] {
        v.simulate_keystrokes(key);
        o.read_with(&v, |s, _| {
            assert_eq!(s.find.as_ref().unwrap().query.text(), expected, "{key}");
            assert!(!ActionId::Save.spec().enabled(&s.action_context(), true));
            assert!(!s.documents.active().unwrap().history.can_undo());
        });
        assert_eq!(state(&o, &v).0, "aa");
    }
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

#[gpui::test]
fn replace_all_replaces_every_match_in_one_undo_step(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa aa");
    open(&mut v);
    replacement(&mut v, "z");
    v.simulate_keystrokes("alt-cmd-enter");
    assert_eq!(state(&o, &v).0, "z z z");
    undo_document(&o, &mut v);
    assert_eq!(state(&o, &v).0, "aa aa aa");
    o.read_with(&v, |s, _| {
        assert!(!s.documents.active().unwrap().history.can_undo())
    });
}
#[gpui::test]
fn replace_all_is_one_document_version_step(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa aa");
    open(&mut v);
    replacement(&mut v, "z");
    let (version, generation, held) = o.update(&mut v, |s, _| {
        let doc = s
            .documents
            .active
            .and_then(|id| s.documents.get_mut(id))
            .unwrap();
        doc.lsp_edits = Some(Vec::new());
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
        (doc.version, doc.syntax.generation, held)
    });
    v.simulate_keystrokes("alt-cmd-enter");
    o.read_with(&v, |s, _| {
        let doc = s.documents.active().unwrap();
        assert_eq!(doc.version, version + 1);
        assert_eq!(doc.syntax.generation, generation + 1);
        let records = doc.lsp_edits.as_ref().unwrap();
        assert_eq!(records.len(), 1, "one document record reaches LSP sync");
        assert_eq!(records[0].edits.len(), 3);
    });
    drop(held);
}
#[gpui::test]
fn replace_all_goes_beyond_the_list_limit(cx: &mut TestAppContext) {
    let original = "aa ".repeat(20_003);
    let (_t, o, mut v) = setup(cx, original.as_bytes());
    open(&mut v);
    o.read_with(&v, |s, _| {
        assert_eq!(s.documents.active().unwrap().find.ranges.len(), 20_000)
    });
    replacement(&mut v, "z");
    v.simulate_keystrokes("alt-cmd-enter");
    assert_eq!(state(&o, &v).0, "z ".repeat(20_003));
}
#[gpui::test]
fn replace_all_above_the_cap_changes_nothing_and_says_so(cx: &mut TestAppContext) {
    for count in [100_001, 100_002] {
        let original = "aa ".repeat(count);
        let (_t, o, mut v) = setup(cx, original.as_bytes());
        open(&mut v);
        replacement(&mut v, "z");
        let before = o.read_with(&v, |s, _| s.documents.active().unwrap().version);
        v.simulate_keystrokes("alt-cmd-enter");
        v.run_until_parked();
        assert_eq!(state(&o, &v).0, original);
        assert_eq!(counter(&o, &v), "Too many matches to replace (100000+)");
        o.read_with(&v, |s, _| {
            let doc = s.documents.active().unwrap();
            assert_eq!(doc.version, before);
            assert!(!doc.history.can_undo());
        });
    }
}
#[gpui::test]
fn replace_all_refusal_clears_on_the_next_query_change(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, "aa ".repeat(100_001).as_bytes());
    open(&mut v);
    replacement(&mut v, "z");
    v.simulate_keystrokes("alt-cmd-enter");
    assert_eq!(counter(&o, &v), "Too many matches to replace (100000+)");
    v.simulate_keystrokes("tab");
    text(&mut v, "missing");
    assert_eq!(counter(&o, &v), "No results");
}
#[gpui::test]
fn replace_all_with_groups_expands_each_match_from_its_own_text(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"a1 b22 c333");
    open(&mut v);
    v.simulate_keystrokes("alt-cmd-r");
    text(&mut v, "([a-z])([0-9]+)");
    replacement(&mut v, "$2-$1");
    v.simulate_keystrokes("alt-cmd-enter");
    assert_eq!(state(&o, &v).0, "1-a 22-b 333-c");
}
#[gpui::test]
fn replace_all_inside_the_scope_leaves_matches_outside_it(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa aa");
    select(&o, &mut v, &[(3, 8)]);
    open(&mut v);
    text(&mut v, "aa");
    v.simulate_keystrokes("alt-cmd-l");
    replacement(&mut v, "z");
    v.simulate_keystrokes("alt-cmd-enter");
    assert_eq!(state(&o, &v).0, "aa z z");
}
#[gpui::test]
fn replace_all_keeps_three_carets_attached_to_their_text(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa X aa Y aa Z");
    select(&o, &mut v, &[(6, 6), (3, 3), (13, 13)]);
    open(&mut v);
    text(&mut v, "aa");
    replacement(&mut v, "z");
    v.simulate_keystrokes("alt-cmd-enter");
    assert_eq!(state(&o, &v).0, "z X z Y z Z");
    assert_eq!(
        selections(&o, &v).selections,
        [
            Selection::caret(5),
            Selection::caret(2),
            Selection::caret(10)
        ]
    );
}
#[gpui::test]
fn replace_all_before_results_arrive_replaces_everything(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa bb bb");
    let release = hold(&o, &mut v);
    open(&mut v);
    text(&mut v, "bb");
    replacement(&mut v, "z");
    v.simulate_keystrokes("alt-cmd-enter");
    assert_eq!(state(&o, &v).0, "aa z z");
    release.send(()).unwrap();
    v.run_until_parked();
    assert_eq!(counter(&o, &v), "No results");
}
#[gpui::test]
fn replace_all_runs_a_pending_syntax_command_first(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa");
    open(&mut v);
    replacement(&mut v, "z");
    let held = pending(&o, &mut v);
    v.simulate_keystrokes("alt-cmd-enter");
    assert_eq!(state(&o, &v).0, "// z z");
    drop(held);
}
#[gpui::test]
fn replace_all_on_a_read_only_document_changes_nothing(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa");
    open(&mut v);
    replacement(&mut v, "z");
    read_only(&o, &mut v);
    o.read_with(&v, |s, _| {
        assert!(
            !ActionId::ReplaceAll
                .spec()
                .enabled(&s.action_context(), true)
        )
    });
    v.simulate_keystrokes("alt-cmd-enter");
    assert_eq!(state(&o, &v).0, "aa aa");
    o.read_with(&v, |s, _| {
        assert!(!s.documents.active().unwrap().history.can_undo())
    });
}
#[gpui::test]
fn replace_all_with_a_line_start_pattern_inserts_at_every_line(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"one\ntwo\n");
    open(&mut v);
    v.simulate_keystrokes("alt-cmd-r");
    text(&mut v, "^");
    replacement(&mut v, "// ");
    v.simulate_keystrokes("alt-cmd-enter");
    assert_eq!(state(&o, &v).0, "// one\n// two\n// ");
}
#[gpui::test]
fn replace_all_in_a_large_file_document_is_one_undo_step(cx: &mut TestAppContext) {
    let original = format!(
        "aa aa\n{}",
        "padding text without the query\n".repeat(700_000)
    );
    assert!(original.len() as u64 > crate::state::file_policy::FILE_THRESHOLDS.large_file_bytes);
    let (_t, o, mut v) = setup(cx, original.as_bytes());
    o.read_with(&v, |s, _| {
        assert!(
            !s.documents
                .active()
                .unwrap()
                .mode
                .language_features_enabled()
        )
    });
    open(&mut v);
    replacement(&mut v, "z");
    v.simulate_keystrokes("alt-cmd-enter");
    assert!(state(&o, &v).0.starts_with("z z\n"));
    undo_document(&o, &mut v);
    assert_eq!(state(&o, &v).0, original);
    o.read_with(&v, |s, _| {
        assert!(!s.documents.active().unwrap().history.can_undo())
    });
}
#[gpui::test]
fn replace_all_in_a_crlf_document_saves_crlf(cx: &mut TestAppContext) {
    let (t, o, mut v) = setup(cx, b"aa\r\naa\r\n");
    open(&mut v);
    v.simulate_keystrokes("alt-cmd-r");
    replacement(&mut v, "a\\nb");
    v.simulate_keystrokes("alt-cmd-enter cmd-s");
    v.run_until_parked();
    assert_eq!(state(&o, &v).0, "a\r\nb\r\na\r\nb\r\n");
    assert_eq!(
        std::fs::read(t.path().join("a.ts")).unwrap(),
        b"a\r\nb\r\na\r\nb\r\n"
    );
}
#[gpui::test]
fn replace_all_without_matches_adds_no_undo_step(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa");
    open(&mut v);
    text(&mut v, "missing");
    replacement(&mut v, "z");
    v.simulate_keystrokes("alt-cmd-enter");
    assert_eq!(state(&o, &v).0, "aa");
    o.read_with(&v, |s, _| {
        assert_eq!(s.documents.active().unwrap().version, 0);
        assert!(!s.documents.active().unwrap().history.can_undo());
    });
}
#[gpui::test]
fn undo_after_replace_all_restores_text_and_carets(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa X aa Y aa Z");
    select(&o, &mut v, &[(6, 6), (3, 3), (13, 13)]);
    let before = selections(&o, &v);
    open(&mut v);
    text(&mut v, "aa");
    replacement(&mut v, "z");
    v.simulate_keystrokes("alt-cmd-enter");
    undo_document(&o, &mut v);
    assert_eq!(state(&o, &v).0, "aa X aa Y aa Z");
    assert_eq!(selections(&o, &v), before);
}

#[gpui::test]
fn replace_all_refusal_survives_late_results_and_navigation(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, "aa ".repeat(100_001).as_bytes());
    let release = hold(&o, &mut v);
    open(&mut v);
    replacement(&mut v, "z");
    v.simulate_keystrokes("alt-cmd-enter");
    v.executor()
        .advance_clock(std::time::Duration::from_millis(250));
    v.run_until_parked();
    assert_eq!(counter(&o, &v), "Too many matches to replace (100000+)");
    release.send(()).unwrap();
    v.run_until_parked();
    assert_eq!(counter(&o, &v), "Too many matches to replace (100000+)");
    v.simulate_keystrokes("tab cmd-g");
    v.run_until_parked();
    assert_eq!(counter(&o, &v), "Too many matches to replace (100000+)");
    v.simulate_keystrokes("alt-cmd-c");
    v.run_until_parked();
    assert!(!counter(&o, &v).starts_with("Too many"));
}
#[gpui::test]
fn replace_all_button_and_invalid_template_keep_the_document_contract(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa aa aa");
    open(&mut v);
    v.simulate_keystrokes("alt-cmd-r");
    replacement(&mut v, "$3");
    let bounds = v.debug_bounds("replace-all").unwrap();
    v.simulate_click(bounds.center(), Modifiers::default());
    v.simulate_keystrokes("alt-cmd-enter");
    assert_eq!(state(&o, &v).0, "aa aa aa");
    text(&mut v, "z");
    let bounds = v.debug_bounds("replace-all").unwrap();
    v.simulate_click(bounds.center(), Modifiers::default());
    assert_eq!(state(&o, &v).0, "z z z");
}

#[gpui::test]
fn replace_all_at_exactly_the_cap_replaces_every_match(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, "aa ".repeat(100_000).as_bytes());
    open(&mut v);
    replacement(&mut v, "z");
    v.simulate_keystrokes("alt-cmd-enter");
    v.run_until_parked();
    assert_eq!(state(&o, &v).0, "z ".repeat(100_000));
    assert_ne!(counter(&o, &v), "Too many matches to replace (100000+)");
    o.read_with(&v, |s, _| {
        assert!(s.documents.active().unwrap().history.can_undo())
    });
}
#[gpui::test]
fn redo_after_undoing_replace_all_restores_text_and_carets(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"aa X aa Y aa Z");
    select(&o, &mut v, &[(6, 6), (3, 3), (13, 13)]);
    open(&mut v);
    text(&mut v, "aa");
    replacement(&mut v, "z");
    v.simulate_keystrokes("alt-cmd-enter");
    let replaced = (state(&o, &v).0, selections(&o, &v));
    assert_eq!(replaced.0, "z X z Y z Z");
    undo_document(&o, &mut v);
    v.simulate_keystrokes("shift-cmd-z");
    v.run_until_parked();
    assert_eq!((state(&o, &v).0, selections(&o, &v)), replaced);
}
#[gpui::test]
fn replace_all_with_a_line_end_pattern_appends_to_every_line(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"one\ntwo");
    open(&mut v);
    v.simulate_keystrokes("alt-cmd-r");
    text(&mut v, "$");
    replacement(&mut v, ";");
    v.simulate_keystrokes("alt-cmd-enter");
    assert_eq!(state(&o, &v).0, "one;\ntwo;");
}
#[gpui::test]
fn replace_one_on_a_line_end_pattern_moves_to_the_next_line(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"ab\ncd");
    open(&mut v);
    v.simulate_keystrokes("alt-cmd-r");
    text(&mut v, "$");
    replacement(&mut v, ";");
    v.simulate_keystrokes("enter enter");
    assert_eq!(state(&o, &v).0, "ab;\ncd;");
}
#[gpui::test]
fn replace_one_on_a_word_boundary_pattern_moves_to_the_next_boundary(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"ab cd");
    open(&mut v);
    v.simulate_keystrokes("alt-cmd-r");
    text(&mut v, "\\b");
    replacement(&mut v, "|");
    v.simulate_keystrokes("enter enter");
    assert_eq!(state(&o, &v).0, "|ab| cd");
}
#[gpui::test]
fn replace_one_on_a_line_start_pattern_moves_to_the_next_line(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"ab\ncd");
    open(&mut v);
    v.simulate_keystrokes("alt-cmd-r");
    text(&mut v, "^");
    replacement(&mut v, "// ");
    v.simulate_keystrokes("enter enter");
    assert_eq!(state(&o, &v).0, "// ab\n// cd");
}
#[gpui::test]
fn replace_with_regex_groups_and_literal_dollars(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"12 cats");
    open(&mut v);
    v.simulate_keystrokes("alt-cmd-r");
    text(&mut v, "(\\d+) (\\w+)");
    replacement(&mut v, "$2 cost $$$1");
    v.simulate_keystrokes("enter");
    assert_eq!(state(&o, &v).0, "cats cost $12");
}

#[gpui::test]
fn option_cmd_enter_with_editor_focus_opens_a_line_above_while_the_replace_bar_is_open(
    cx: &mut TestAppContext,
) {
    let (_temp, owner, mut v) = setup(cx, b"aa\naa");
    open(&mut v);
    text(&mut v, "aa");
    replacement(&mut v, "z");
    v.update(|window, app| owner.update(app, |view, cx| view.focus_editor(window, cx)));
    select(&owner, &mut v, &[(0, 0)]);
    v.run_until_parked();
    assert!(v.debug_bounds("replace-field").is_some());
    v.simulate_keystrokes("alt-cmd-enter");
    assert_eq!(state(&owner, &v), ("\naa\naa".into(), Selection::caret(0)));
    assert!(v.debug_bounds("replace-field").is_some());
}

#[gpui::test]
fn option_cmd_enter_in_the_find_field_replaces_all_and_shift_cmd_enter_leaves_the_document(
    cx: &mut TestAppContext,
) {
    let (_temp, o, mut v) = setup(cx, b"aa(x aa aa");
    open(&mut v);
    text(&mut v, "aa");
    replacement(&mut v, "z");
    v.simulate_keystrokes("tab");
    v.run_until_parked();
    o.read_with(&v, |s, _| {
        assert_eq!(s.find.as_ref().unwrap().focused, Field::Find)
    });
    v.simulate_keystrokes("shift-cmd-enter");
    v.run_until_parked();
    assert_eq!(state(&o, &v).0, "aa(x aa aa");
    v.simulate_keystrokes("alt-cmd-enter");
    v.run_until_parked();
    assert_eq!(state(&o, &v).0, "z(x z z");
    o.read_with(&v, |s, _| {
        assert_eq!(s.find.as_ref().unwrap().focused, Field::Find)
    });
}

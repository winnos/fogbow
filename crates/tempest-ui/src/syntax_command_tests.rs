use crate::{
    foundation::Foundation,
    input::tests::{setup, setup_document, state},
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
            id: ActionId::DuplicateLine.try_into().unwrap(),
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

fn select(owner: &Entity<Foundation>, v: &mut VisualTestContext, ranges: &[(usize, usize)]) {
    owner.update(v, |s, cx| {
        s.flush_pending_syntax(cx);
        s.documents
            .active
            .and_then(|id| s.documents.get_mut(id))
            .unwrap()
            .selections = tempest_text::SelectionSet {
            selections: ranges
                .iter()
                .map(|(anchor, head)| Selection {
                    anchor: *anchor,
                    head: *head,
                })
                .collect(),
        };
        s.reset_caret(cx);
    });
    v.run_until_parked();
}
fn selected(owner: &Entity<Foundation>, v: &VisualTestContext) -> String {
    owner.read_with(v, |s, _| {
        let doc = s.documents.active().unwrap();
        doc.buffer
            .as_ref()
            .unwrap()
            .slice(doc.selections.selections[0].range())
            .unwrap()
            .to_string()
    })
}
fn file_type(
    temp: &tempfile::TempDir,
    owner: &Entity<Foundation>,
    v: &mut VisualTestContext,
    name: &str,
) {
    let source = state(owner, v).0;
    let path = temp.path().join(name);
    std::fs::write(&path, source).unwrap();
    owner.update(v, |s, cx| s.open_document(path, cx));
    v.run_until_parked();
}
fn hold_job(
    owner: &Entity<Foundation>,
    v: &mut VisualTestContext,
) -> crate::state::syntax::SyntaxJob {
    owner.update(v, |s, _| {
        let doc = s
            .documents
            .active
            .and_then(|id| s.documents.get_mut(id))
            .unwrap();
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
fn finish_job(
    owner: &Entity<Foundation>,
    v: &mut VisualTestContext,
    job: crate::state::syntax::SyntaxJob,
) {
    let result = std::thread::spawn(move || job.run()).join().unwrap();
    owner.update(v, |s, cx| {
        let doc = s
            .documents
            .active
            .and_then(|id| s.documents.get_mut(id))
            .unwrap();
        doc.syntax.finish(result, doc.version);
        let id = doc.id;
        let ranges = doc.syntax.desired();
        s.request_syntax(id, ranges, cx);
    });
    v.run_until_parked();
}
#[gpui::test]
fn expand_goes_argument_arguments_call_statement_block(cx: &mut TestAppContext) {
    let source = "function f() {\n  g(alpha);\n}\n";
    let (_t, o, mut v) = setup(cx, source.as_bytes());
    let caret = source.find("alpha").unwrap() + 2;
    select(&o, &mut v, &[(caret, caret)]);
    for expected in [
        "alpha",
        "(alpha)",
        "g(alpha)",
        "g(alpha);",
        "{\n  g(alpha);\n}",
    ] {
        v.simulate_keystrokes("ctrl-shift-right");
        assert_eq!(selected(&o, &v), expected);
    }
}
#[gpui::test]
fn shrink_returns_through_the_same_steps(cx: &mut TestAppContext) {
    let source = "function f() {\n  g(alpha);\n}\n";
    let (_t, o, mut v) = setup(cx, source.as_bytes());
    let caret = source.find("alpha").unwrap() + 2;
    select(&o, &mut v, &[(caret, caret)]);
    v.simulate_keystrokes(
        "ctrl-shift-right ctrl-shift-right ctrl-shift-right ctrl-shift-right ctrl-shift-right",
    );
    for expected in ["g(alpha);", "g(alpha)", "(alpha)", "alpha", ""] {
        v.simulate_keystrokes("ctrl-shift-left");
        assert_eq!(selected(&o, &v), expected);
    }
    assert_eq!(state(&o, &v).1, Selection::caret(caret));
}
#[gpui::test]
fn expand_from_three_carets_grows_each_and_merges_overlaps(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"g(alpha, beta);");
    select(&o, &mut v, &[(3, 3), (5, 5), (10, 10)]);
    v.simulate_keystrokes("ctrl-shift-right");
    o.read_with(&v, |s, _| {
        assert_eq!(s.documents.active().unwrap().selections.selections.len(), 2)
    });
    v.simulate_keystrokes("ctrl-shift-right");
    assert_eq!(selected(&o, &v), "(alpha, beta)");
    o.read_with(&v, |s, _| {
        assert_eq!(s.documents.active().unwrap().selections.selections.len(), 1)
    });
    v.simulate_keystrokes("ctrl-shift-left ctrl-shift-left");
    o.read_with(&v, |s, _| {
        assert_eq!(s.documents.active().unwrap().selections.selections.len(), 3)
    });
}
#[gpui::test]
fn first_step_is_one_hump_when_camel_humps_is_on(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"getElementById");
    o.update(&mut v, |s, cx| {
        s.apply_settings(
            Ok(crate::state::settings::Settings {
                camel_humps: true,
                ..Default::default()
            }),
            cx,
        )
    });
    select(&o, &mut v, &[(5, 5)]);
    v.simulate_keystrokes("ctrl-shift-right");
    assert_eq!(selected(&o, &v), "Element");
    v.simulate_keystrokes("ctrl-shift-right");
    assert_eq!(selected(&o, &v), "getElementById");
}
#[gpui::test]
fn expand_without_a_tree_goes_word_line_document(cx: &mut TestAppContext) {
    let (t, o, mut v) = setup(cx, b"one two\nnext");
    file_type(&t, &o, &mut v, "a.txt");
    select(&o, &mut v, &[(1, 1)]);
    for expected in ["one", "one two\n", "one two\nnext"] {
        v.simulate_keystrokes("ctrl-shift-right");
        assert_eq!(selected(&o, &v), expected);
        o.read_with(&v, |s, _| {
            assert!(
                s.documents
                    .active()
                    .unwrap()
                    .syntax
                    .pending_command
                    .is_none()
            )
        });
    }
}
#[gpui::test]
fn expand_right_after_typing_waits_for_the_tree(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"g(alpha);");
    select(&o, &mut v, &[(4, 4)]);
    let held = hold_job(&o, &mut v);
    v.simulate_keystrokes("x ctrl-shift-right");
    assert_eq!(state(&o, &v).1, Selection::caret(5));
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
    finish_job(&o, &mut v, held);
    assert_eq!(selected(&o, &v), "alxpha");
    o.read_with(&v, |s, _| {
        assert!(
            s.documents
                .active()
                .unwrap()
                .syntax
                .pending_command
                .is_none()
        )
    });
}
#[gpui::test]
fn moving_the_caret_clears_the_shrink_stack(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"g(alpha);");
    select(&o, &mut v, &[(4, 4)]);
    v.simulate_keystrokes("ctrl-shift-right right left ctrl-shift-left");
    assert_eq!(state(&o, &v).1, Selection::caret(6));
}
#[gpui::test]
fn expand_inside_jsx_selects_the_element(cx: &mut TestAppContext) {
    let (t, o, mut v) = setup(cx, b"const x = <div>hello</div>;");
    file_type(&t, &o, &mut v, "a.tsx");
    select(&o, &mut v, &[(16, 16)]);
    v.simulate_keystrokes("ctrl-shift-right ctrl-shift-right");
    assert_eq!(selected(&o, &v), "<div>hello</div>");
}

#[gpui::test]
fn system_paste_flushes_the_pending_command_before_inserting(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc");
    v.simulate_input("Q");
    assert_eq!(state(&o, &v).0, "Qabc");
    pending(&o, &mut v);
    v.update(|w, app| {
        o.update(app, |s, cx| {
            s.paste(gpui::ClipboardItem::new_string("X".into()), w, cx);
        })
    });
    assert_eq!(state(&o, &v).0, "Qabc\nQXabc");
}
#[gpui::test]
fn system_selection_flushes_the_pending_command_before_setting_the_range(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc");
    pending(&o, &mut v);
    v.update(|w, app| {
        o.update(app, |s, cx| {
            s.set_selected_text_range(1..2, w, cx);
        })
    });
    assert_eq!(
        state(&o, &v),
        ("abc\nabc".into(), Selection { anchor: 1, head: 2 })
    );
}

#[gpui::test]
fn matching_bracket_jumps_between_the_parens_of_a_call(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"g(alpha);");
    select(&o, &mut v, &[(1, 1)]);
    v.simulate_keystrokes("cmd-|");
    assert_eq!(state(&o, &v).1, Selection::caret(7));
    v.simulate_keystrokes("cmd-|");
    assert_eq!(state(&o, &v).1, Selection::caret(1));
}
#[gpui::test]
fn bracket_inside_a_string_is_not_matched_with_a_tree(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"const s = '(x)';");
    select(&o, &mut v, &[(11, 11)]);
    v.simulate_keystrokes("cmd-|");
    assert_eq!(state(&o, &v).1, Selection::caret(11));
}
#[gpui::test]
fn caret_with_no_enclosing_bracket_stays(cx: &mut TestAppContext) {
    let (t, o, mut v) = setup(cx, b"g(a); plain");
    for plain in [false, true] {
        if plain {
            file_type(&t, &o, &mut v, "a.txt");
        }
        select(&o, &mut v, &[(11, 11)]);
        v.simulate_keystrokes("cmd-| ctrl-alt-[ ctrl-alt-]");
        assert_eq!(state(&o, &v).1, Selection::caret(11));
    }
}
#[gpui::test]
fn block_start_and_end_go_to_the_enclosing_braces(cx: &mut TestAppContext) {
    let (t, o, mut v) = setup(cx, b"function f() {\n g(a);\n}");
    for plain in [false, true] {
        if plain {
            file_type(&t, &o, &mut v, "a.txt");
        }
        select(&o, &mut v, &[(17, 17)]);
        v.simulate_keystrokes("ctrl-alt-[");
        assert_eq!(state(&o, &v).1, Selection::caret(13));
        select(&o, &mut v, &[(17, 17)]);
        v.simulate_keystrokes("ctrl-alt-]");
        assert_eq!(state(&o, &v).1, Selection::caret(22));
    }
}
#[gpui::test]
fn matching_bracket_without_a_tree_uses_the_depth_scan(cx: &mut TestAppContext) {
    let (t, o, mut v) = setup(cx, b"f(a[0], (b));");
    file_type(&t, &o, &mut v, "a.txt");
    select(&o, &mut v, &[(1, 1)]);
    v.simulate_keystrokes("cmd-|");
    assert_eq!(state(&o, &v).1, Selection::caret(11));
    v.simulate_keystrokes("cmd-|");
    assert_eq!(state(&o, &v).1, Selection::caret(1));
    select(&o, &mut v, &[(4, 4)]);
    v.simulate_keystrokes("cmd-|");
    assert_eq!(state(&o, &v).1, Selection::caret(5));
}
#[test]
fn depth_scan_gives_up_past_its_byte_limit() {
    let text = format!("({})", "x".repeat(100_001));
    let buffer = tempest_text::Buffer::new(&text);
    assert!(crate::state::brackets::scan_pair(&buffer, 0, false).is_none());
    assert!(crate::state::brackets::scan_pair(&buffer, text.len() - 1, false).is_none());
}
#[gpui::test]
fn matching_bracket_moves_every_caret(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"g(a); h(b);");
    select(&o, &mut v, &[(7, 7), (1, 1)]);
    v.simulate_keystrokes("cmd-|");
    o.read_with(&v, |s, _| {
        assert_eq!(
            s.documents.active().unwrap().selections.selections,
            vec![Selection::caret(9), Selection::caret(3)]
        )
    });
}
#[gpui::test]
fn matching_bracket_default_matches_the_keystroke_macos_reports(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"g(a);");
    select(&o, &mut v, &[(1, 1)]);
    v.simulate_keystrokes("cmd-|");
    assert_eq!(state(&o, &v).1, Selection::caret(3));
    assert_eq!(
        ActionId::MoveToMatchingBracket
            .spec()
            .shortcut
            .unwrap()
            .keystroke(),
        "cmd-|"
    );
}

#[gpui::test]
fn matching_bracket_with_a_stale_tree_waits_for_the_current_tree(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"g(a);");
    select(&o, &mut v, &[(2, 2)]);
    let held = hold_job(&o, &mut v);
    v.simulate_keystrokes("x cmd-|");
    assert_eq!(state(&o, &v).1, Selection::caret(3));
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
    finish_job(&o, &mut v, held);
    assert_eq!(state(&o, &v).1, Selection::caret(4));
}

#[gpui::test]
fn line_inside_jsx_children_uses_the_brace_comment(cx: &mut TestAppContext) {
    let source = "const v = <div>\n  hello\n</div>;";
    let (t, o, mut v) = setup(cx, source.as_bytes());
    file_type(&t, &o, &mut v, "a.tsx");
    let caret = source.find("hello").unwrap() + 1;
    select(&o, &mut v, &[(caret, caret)]);
    v.simulate_keystrokes("cmd-/");
    assert_eq!(state(&o, &v).0, "const v = <div>\n  {/* hello */}\n</div>;");
    v.simulate_keystrokes("cmd-/");
    assert_eq!(state(&o, &v).0, source);
    assert_eq!(state(&o, &v).1, Selection::caret(caret));
}
#[gpui::test]
fn jsx_attribute_line_uses_the_line_comment(cx: &mut TestAppContext) {
    let source = "const v = <div\n  title='hello'\n/>;";
    let (t, o, mut v) = setup(cx, source.as_bytes());
    file_type(&t, &o, &mut v, "a.tsx");
    let caret = source.find("title").unwrap() + 1;
    select(&o, &mut v, &[(caret, caret)]);
    v.simulate_keystrokes("cmd-/");
    assert_eq!(state(&o, &v).0, "const v = <div\n  // title='hello'\n/>;");
}
#[gpui::test]
fn toggle_comment_right_after_typing_in_jsx_uses_the_brace_comment(cx: &mut TestAppContext) {
    let source = "const v = <div>\n  hello\n</div>;";
    let (t, o, mut v) = setup(cx, source.as_bytes());
    file_type(&t, &o, &mut v, "a.tsx");
    let caret = source.find("hello").unwrap() + 2;
    select(&o, &mut v, &[(caret, caret)]);
    let held = hold_job(&o, &mut v);
    v.simulate_keystrokes("x cmd-/");
    let text = state(&o, &v).0;
    assert!(!text.contains("//"), "unexpected early fallback: {text}");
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
    finish_job(&o, &mut v, held);
    assert_eq!(
        state(&o, &v).0,
        "const v = <div>\n  {/* hexllo */}\n</div>;"
    );
}
#[gpui::test]
fn stale_tree_past_the_bound_uses_the_fallback(cx: &mut TestAppContext) {
    let source = "const v = <div>\n  hello\n</div>;";
    let (t, o, mut v) = setup(cx, source.as_bytes());
    file_type(&t, &o, &mut v, "a.tsx");
    let caret = source.find("hello").unwrap() + 2;
    select(&o, &mut v, &[(caret, caret)]);
    let held = hold_job(&o, &mut v);
    v.simulate_keystrokes("x cmd-/");
    v.executor().advance_clock(Duration::from_millis(100));
    v.run_until_parked();
    assert_eq!(state(&o, &v).0, "const v = <div>\n  // hexllo\n</div>;");
    o.read_with(&v, |s, _| {
        assert!(
            s.documents
                .active()
                .unwrap()
                .syntax
                .pending_command
                .is_none()
        )
    });
    finish_job(&o, &mut v, held);
}
#[gpui::test]
fn typing_while_toggle_comment_waits_runs_the_comment_first(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"g(a);");
    let held = hold_job(&o, &mut v);
    v.simulate_keystrokes("x cmd-/ y");
    assert_eq!(state(&o, &v).0, "// xyg(a);");
    finish_job(&o, &mut v, held);
}
#[gpui::test]
fn toggle_comment_in_tsconfig_uses_line_comments(cx: &mut TestAppContext) {
    let (t, o, mut v) = setup(cx, b"{}");
    file_type(&t, &o, &mut v, "tsconfig.build.json");
    v.simulate_keystrokes("cmd-/");
    assert_eq!(state(&o, &v).0, "// {}");
}
#[gpui::test]
fn toggle_comment_in_the_settings_file_uses_line_comments(cx: &mut TestAppContext) {
    let (t, o, mut v) = setup(cx, b"{}");
    o.update(&mut v, |s, _| {
        s.config_directory = Some(t.path().to_owned())
    });
    for name in ["settings.json", "keymap.json"] {
        file_type(&t, &o, &mut v, name);
        v.simulate_keystrokes("cmd-/");
        assert_eq!(state(&o, &v).0, "// {}");
        v.simulate_keystrokes("cmd-/");
        assert_eq!(state(&o, &v).0, "{}");
    }
}
#[gpui::test]
fn toggle_comment_is_disabled_in_other_json_files(cx: &mut TestAppContext) {
    let (t, o, mut v) = setup(cx, b"{}");
    file_type(&t, &o, &mut v, "package.json");
    o.read_with(&v, |s, _| {
        assert!(
            !ActionId::ToggleComment
                .spec()
                .enabled(&s.action_context(), true)
        )
    });
    v.simulate_keystrokes("cmd-/");
    assert_eq!(state(&o, &v).0, "{}");
}
#[gpui::test]
fn comment_at_two_carets_is_one_undo_step(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"a\nb");
    select(&o, &mut v, &[(2, 2), (0, 0)]);
    v.simulate_keystrokes("cmd-/");
    assert_eq!(state(&o, &v).0, "// a\n// b");
    o.read_with(&v, |s, _| {
        assert_eq!(s.documents.active().unwrap().version, 1)
    });
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&o, &v).0, "a\nb");
}
#[gpui::test]
fn caret_keeps_its_place_in_the_commented_text(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"  abc");
    select(&o, &mut v, &[(4, 4)]);
    v.simulate_keystrokes("cmd-/");
    assert_eq!(state(&o, &v), ("  // abc".into(), Selection::caret(7)));
    v.simulate_keystrokes("cmd-/");
    assert_eq!(state(&o, &v), ("  abc".into(), Selection::caret(4)));
}

#[gpui::test]
fn toggle_comment_without_a_tree_uses_the_line_token_at_once(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"a");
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
        cx.notify();
    });
    v.run_until_parked();
    v.simulate_keystrokes("cmd-/");
    assert_eq!(state(&o, &v).0, "// a");
    o.read_with(&v, |s, _| {
        assert!(
            s.documents
                .active()
                .unwrap()
                .syntax
                .pending_command
                .is_none()
        )
    });
}
#[gpui::test]
fn comment_tokens_follow_the_configured_symlink_target(cx: &mut TestAppContext) {
    let (t, o, mut v) = setup(cx, b"{}");
    let directory = t.path().join("config");
    std::fs::create_dir(&directory).unwrap();
    let target = t.path().join("custom.json");
    std::fs::write(&target, "{}").unwrap();
    std::os::unix::fs::symlink(&target, directory.join("settings.json")).unwrap();
    o.update(&mut v, |s, cx| {
        s.config_directory = Some(directory.clone());
        s.open_document(directory.join("settings.json"), cx);
    });
    v.run_until_parked();
    o.read_with(&v, |s, _| {
        assert_eq!(
            s.documents.active().unwrap().path,
            target.canonicalize().unwrap()
        )
    });
    v.simulate_keystrokes("cmd-/");
    assert_eq!(state(&o, &v).0, "// {}");
}

#[gpui::test]
fn selection_is_wrapped_in_a_block_comment(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"alpha");
    select(&o, &mut v, &[(0, 5)]);
    v.simulate_keystrokes("alt-shift-a");
    assert_eq!(
        state(&o, &v),
        ("/* alpha */".into(), Selection { anchor: 3, head: 8 })
    );
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&o, &v).0, "alpha");
}
#[gpui::test]
fn wrapped_selection_is_unwrapped(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"/* alpha */");
    select(&o, &mut v, &[(0, 11)]);
    v.simulate_keystrokes("alt-shift-a");
    assert_eq!(
        state(&o, &v),
        ("alpha".into(), Selection { anchor: 0, head: 5 })
    );
}
#[gpui::test]
fn empty_selection_gets_an_empty_pair_with_the_caret_inside(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"alpha");
    v.simulate_keystrokes("alt-shift-a");
    assert_eq!(state(&o, &v), ("/*  */alpha".into(), Selection::caret(3)));
    v.simulate_keystrokes("alt-shift-a");
    assert_eq!(state(&o, &v), ("alpha".into(), Selection::caret(0)));
}

#[gpui::test]
fn rust_line_and_block_comments_round_trip(cx: &mut TestAppContext) {
    let source = "fn example() {}";
    let (_temp, o, mut v) = setup_document(cx, "example.rs", source.as_bytes());

    v.simulate_keystrokes("cmd-/");
    assert_eq!(state(&o, &v).0, "// fn example() {}");
    v.simulate_keystrokes("cmd-/");
    assert_eq!(state(&o, &v).0, source);

    select(&o, &mut v, &[(0, source.len())]);
    v.simulate_keystrokes("alt-shift-a");
    assert_eq!(state(&o, &v).0, "/* fn example() {} */");
    v.simulate_keystrokes("alt-shift-a");
    assert_eq!(state(&o, &v).0, source);
}

#[gpui::test]
fn block_comment_among_jsx_children_uses_braces(cx: &mut TestAppContext) {
    let source = "const v = <div>hello</div>;";
    let (t, o, mut v) = setup(cx, source.as_bytes());
    file_type(&t, &o, &mut v, "a.tsx");
    select(&o, &mut v, &[(15, 20)]);
    v.simulate_keystrokes("alt-shift-a");
    assert_eq!(state(&o, &v).0, "const v = <div>{/* hello */}</div>;");
    v.simulate_keystrokes("alt-shift-a");
    assert_eq!(state(&o, &v).0, source);
}
#[gpui::test]
fn block_comment_is_disabled_in_other_json_files(cx: &mut TestAppContext) {
    let (t, o, mut v) = setup(cx, b"{}");
    file_type(&t, &o, &mut v, "package.json");
    o.read_with(&v, |s, _| {
        assert!(
            !ActionId::ToggleBlockComment
                .spec()
                .enabled(&s.action_context(), true)
        )
    });
    v.simulate_keystrokes("alt-shift-a");
    assert_eq!(state(&o, &v).0, "{}");
}
#[gpui::test]
fn block_comment_without_a_tree_uses_plain_tokens_at_every_caret(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"a b");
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
        cx.notify();
    });
    select(&o, &mut v, &[(2, 3), (0, 1)]);
    v.simulate_keystrokes("alt-shift-a");
    assert_eq!(state(&o, &v).0, "/* a */ /* b */");
    o.read_with(&v, |s, _| {
        assert_eq!(s.documents.active().unwrap().version, 1)
    });
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&o, &v).0, "a b");
}
#[gpui::test]
fn block_comment_waits_for_a_fresh_jsx_tree(cx: &mut TestAppContext) {
    let source = "const v = <div>hello</div>;";
    let (t, o, mut v) = setup(cx, source.as_bytes());
    file_type(&t, &o, &mut v, "a.tsx");
    select(&o, &mut v, &[(17, 17)]);
    let held = hold_job(&o, &mut v);
    v.simulate_keystrokes("x alt-shift-a");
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
    finish_job(&o, &mut v, held);
    assert_eq!(state(&o, &v).0, "const v = <div>hex{/*  */}llo</div>;");
}

#[gpui::test]
fn misindented_function_body_is_fixed_and_no_other_byte_changes(cx: &mut TestAppContext) {
    let source = "function f() {\n x(); \n      }\nconst untouched = 42;";
    let (_t, o, mut v) = setup(cx, source.as_bytes());
    let start = source.find(" x").unwrap();
    let end = source.find("const untouched").unwrap();
    select(&o, &mut v, &[(start, end)]);
    v.simulate_keystrokes("ctrl-alt-i");
    assert_eq!(
        state(&o, &v).0,
        "function f() {\n    x(); \n}\nconst untouched = 42;"
    );
}
#[gpui::test]
fn closing_brace_lines_up_with_its_opener_line(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"function f() {\n if (x) {\n y();\n          }\n   }\n");
    v.simulate_keystrokes("cmd-a ctrl-alt-i");
    assert_eq!(
        state(&o, &v).0,
        "function f() {\n    if (x) {\n        y();\n    }\n}\n"
    );
}
#[gpui::test]
fn template_string_lines_are_left_alone(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(
        cx,
        b"function f() {\nconst s = `one\n   two\n weird`;\nx();\n}",
    );
    v.simulate_keystrokes("cmd-a ctrl-alt-i");
    assert_eq!(
        state(&o, &v).0,
        "function f() {\n    const s = `one\n   two\n weird`;\n    x();\n}"
    );
}
#[gpui::test]
fn jsx_children_are_indented_one_level(cx: &mut TestAppContext) {
    let (t, o, mut v) = setup(cx, b"const v = <div>\n<span/>\n</div>;");
    file_type(&t, &o, &mut v, "a.tsx");
    v.simulate_keystrokes("cmd-a ctrl-alt-i");
    assert_eq!(state(&o, &v).0, "const v = <div>\n    <span/>\n</div>;");
}
#[gpui::test]
fn reindent_without_a_tree_uses_bracket_depth(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"function f() {\n\n x();\n     }\n");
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
        cx.notify();
    });
    v.run_until_parked();
    v.simulate_keystrokes("cmd-a ctrl-alt-i");
    assert_eq!(state(&o, &v).0, "function f() {\n\n    x();\n}\n");
    o.read_with(&v, |s, _| {
        assert!(
            s.documents
                .active()
                .unwrap()
                .syntax
                .pending_command
                .is_none()
        )
    });
}
#[gpui::test]
fn reindent_uses_tabs_under_indent_style_tab(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"function f() {\nx();\n}");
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
    v.simulate_keystrokes("cmd-a ctrl-alt-i");
    assert_eq!(state(&o, &v).0, "function f() {\n\tx();\n}");
}
#[gpui::test]
fn reindent_is_one_undo_step(cx: &mut TestAppContext) {
    let source = "function f() {\nx();\ny();\n}";
    let (_t, o, mut v) = setup(cx, source.as_bytes());
    v.simulate_keystrokes("cmd-a ctrl-alt-i");
    assert_eq!(state(&o, &v).0, "function f() {\n    x();\n    y();\n}");
    o.read_with(&v, |s, _| {
        assert_eq!(s.documents.active().unwrap().version, 1)
    });
    v.simulate_keystrokes("cmd-z");
    assert_eq!(
        state(&o, &v),
        (
            source.into(),
            Selection {
                anchor: 0,
                head: source.len()
            }
        )
    );
}
#[gpui::test]
fn reindent_preserves_block_comment_lines(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"function f() {\n /* hi\n   there\n */\nx();\n}");
    v.simulate_keystrokes("cmd-a ctrl-alt-i");
    assert_eq!(
        state(&o, &v).0,
        "function f() {\n /* hi\n   there\n */\n    x();\n}"
    );
}
#[gpui::test]
fn reindent_waits_for_the_tree_or_uses_its_deadline_fallback(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"function f() {\nx();\n}");
    select(&o, &mut v, &[(16, 16)]);
    let held = hold_job(&o, &mut v);
    v.simulate_keystrokes("y ctrl-alt-i");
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
    finish_job(&o, &mut v, held);
    assert_eq!(state(&o, &v).0, "function f() {\n    xy();\n}");
    let held = hold_job(&o, &mut v);
    v.simulate_keystrokes("cmd-left delete ctrl-alt-i");
    assert_eq!(state(&o, &v).0, "function f() {\n   xy();\n}");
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
    v.executor().advance_clock(Duration::from_millis(100));
    v.run_until_parked();
    o.read_with(&v, |s, _| {
        let doc = s.documents.active().unwrap();
        assert!(doc.syntax.tree(doc.version).is_none());
        assert!(doc.syntax.pending_command.is_none());
    });
    assert_eq!(state(&o, &v).0, "function f() {\n    xy();\n}");
    finish_job(&o, &mut v, held);
}

#[gpui::test]
fn navigation_flushes_pending_syntax_before_placing_the_caret(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc");
    pending(&o, &mut v);
    o.update(&mut v, |s, cx| {
        let id = s.documents.active.unwrap();
        s.place_navigation(id, 1, cx);
    });
    assert_eq!(state(&o, &v), ("abc\nabc".into(), Selection::caret(1)));
}
#[gpui::test]
fn opening_a_picker_flushes_pending_syntax_before_query_input(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc");
    pending(&o, &mut v);
    v.simulate_keystrokes("shift-cmd-p x");
    assert_eq!(state(&o, &v).0, "abc\nabc");
    o.read_with(&v, |s, _| {
        assert_eq!(s.line_input.as_ref().unwrap().text(), "x")
    });
}
#[gpui::test]
fn every_kind_of_edit_flushes_the_pending_command_first(cx: &mut TestAppContext) {
    // Pending duplicate of "abc", caret after "a"; then one edit at the moved caret.
    let cases = [
        ("alt-down", "abc\ndef\nabc"),
        ("tab", "abc\na    bc\ndef"),
        ("enter", "abc\na\nbc\ndef"),
        ("delete", "abc\nac\ndef"),
        ("alt-backspace", "abc\nbc\ndef"),
        ("cmd-x", "abc\ndef"),
        ("cmd-z", "abc\ndef"),
        ("shift-cmd-k", "abc\ndef"),
        ("cmd-enter", "abc\nabc\n\ndef"),
        ("cmd-/", "abc\n// abc\ndef"),
    ];
    for (keys, expected) in cases {
        let (_t, o, mut v) = setup(cx, b"abc\ndef");
        select(&o, &mut v, &[(1, 1)]);
        pending(&o, &mut v);
        v.simulate_keystrokes(keys);
        v.run_until_parked();
        assert_eq!(state(&o, &v).0, expected, "after {keys}");
    }
}
#[gpui::test]
fn paired_typing_flushes_the_pending_command_first(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc\ndef");
    select(&o, &mut v, &[(3, 3)]);
    pending(&o, &mut v);
    v.simulate_input("(");
    assert_eq!(state(&o, &v).0, "abc\nabc()\ndef");
}
#[gpui::test]
fn comment_commands_are_disabled_in_a_file_with_no_language(cx: &mut TestAppContext) {
    let (t, o, mut v) = setup(cx, b"plain\ntext");
    file_type(&t, &o, &mut v, "notes.txt");
    o.read_with(&v, |s, _| {
        let context = s.action_context();
        assert!(!ActionId::ToggleComment.spec().enabled(&context, true));
        assert!(!ActionId::ToggleBlockComment.spec().enabled(&context, true));
    });
    v.simulate_keystrokes("cmd-a cmd-/ alt-shift-a");
    assert_eq!(state(&o, &v).0, "plain\ntext");
}

#[gpui::test]
fn structural_navigation_waits_for_fresh_syntax_before_skipping_string_brackets(
    cx: &mut TestAppContext,
) {
    for (source, key, from, to) in [
        ("f(\")\")", "cmd-|", 1, 5),
        ("function f() { const s = \"}\"; }", "ctrl-alt-]", 13, 30),
        ("function f() { const s = \"}\"; }", "ctrl-alt-[", 30, 13),
    ] {
        let (_t, o, mut v) = setup(cx, source.as_bytes());
        select(&o, &mut v, &[(from, from)]);
        let held = hold_job(&o, &mut v);
        o.update(&mut v, |s, _| {
            let doc = s.documents.get_mut(s.documents.active.unwrap()).unwrap();
            let end = doc.buffer.as_ref().unwrap().len_bytes();
            doc.apply(
                &tempest_text::Transaction::new(
                    vec![tempest_text::Change::new(end..end, " ")],
                    doc.selections.clone(),
                    doc.selections.clone(),
                ),
                tempest_text::EditKind::Isolated,
                Duration::ZERO,
            )
            .unwrap();
        });
        v.simulate_keystrokes(key);
        assert_eq!(state(&o, &v).1, Selection::caret(from), "{key}");
        o.read_with(&v, |s, _| {
            assert!(
                s.documents
                    .active()
                    .unwrap()
                    .syntax
                    .pending_command
                    .is_some(),
                "{key}"
            );
        });
        finish_job(&o, &mut v, held);
        assert_eq!(state(&o, &v).1, Selection::caret(to), "{key}");
    }
}

#[gpui::test]
fn structural_navigation_uses_the_text_scan_only_at_the_deadline(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"f(\")\")");
    select(&o, &mut v, &[(1, 1)]);
    let held = hold_job(&o, &mut v);
    o.update(&mut v, |s, _| {
        let doc = s.documents.get_mut(s.documents.active.unwrap()).unwrap();
        let end = doc.buffer.as_ref().unwrap().len_bytes();
        doc.apply(
            &tempest_text::Transaction::new(
                vec![tempest_text::Change::new(end..end, " ")],
                doc.selections.clone(),
                doc.selections.clone(),
            ),
            tempest_text::EditKind::Isolated,
            Duration::ZERO,
        )
        .unwrap();
    });
    v.simulate_keystrokes("cmd-|");
    assert_eq!(state(&o, &v).1, Selection::caret(1));
    v.executor().advance_clock(Duration::from_millis(99));
    v.run_until_parked();
    assert_eq!(state(&o, &v).1, Selection::caret(1));
    v.executor().advance_clock(Duration::from_millis(1));
    v.run_until_parked();
    assert_eq!(state(&o, &v).1, Selection::caret(3));
    finish_job(&o, &mut v, held);
    assert_eq!(state(&o, &v).1, Selection::caret(3));
}

#[gpui::test]
fn typing_interrupts_structural_navigation_by_running_it_before_the_text(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"f(\")\")");
    select(&o, &mut v, &[(1, 1)]);
    let held = hold_job(&o, &mut v);
    o.update(&mut v, |s, _| {
        let doc = s.documents.get_mut(s.documents.active.unwrap()).unwrap();
        let end = doc.buffer.as_ref().unwrap().len_bytes();
        doc.apply(
            &tempest_text::Transaction::new(
                vec![tempest_text::Change::new(end..end, " ")],
                doc.selections.clone(),
                doc.selections.clone(),
            ),
            tempest_text::EditKind::Isolated,
            Duration::ZERO,
        )
        .unwrap();
    });
    v.simulate_keystrokes("cmd-| x");
    // An intervening key flushes the pending navigation with the available scan.
    assert_eq!(state(&o, &v), ("f(\"x)\") ".into(), Selection::caret(4)));
    o.read_with(&v, |s, _| {
        assert!(
            s.documents
                .active()
                .unwrap()
                .syntax
                .pending_command
                .is_none()
        );
    });
    finish_job(&o, &mut v, held);
    assert_eq!(state(&o, &v).1, Selection::caret(4));
}

#[gpui::test]
fn action_context_building_does_not_resolve_config_identities(cx: &mut TestAppContext) {
    for name in ["settings.json", "keymap.json"] {
        let (t, o, mut v) = setup(cx, b"{}");
        let directory = t.path().join("config");
        std::fs::create_dir(&directory).unwrap();
        let target = t.path().join("custom.json");
        std::fs::write(&target, "{}").unwrap();
        std::os::unix::fs::symlink(&target, directory.join(name)).unwrap();
        o.update(&mut v, |s, cx| {
            s.config_directory = Some(directory.clone());
            s.open_document(target.clone(), cx);
        });
        v.run_until_parked();
        o.read_with(&v, |s, _| {
            let before = tempest_syntax::config_identity_reads();
            for _ in 0..100 {
                assert!(s.action_context().has_comment_token);
            }
            assert_eq!(tempest_syntax::config_identity_reads() - before, 0);
        });
        file_type(&t, &o, &mut v, "package.json");
        o.read_with(&v, |s, _| {
            let before = tempest_syntax::config_identity_reads();
            assert!(!s.action_context().has_comment_token);
            assert_eq!(tempest_syntax::config_identity_reads() - before, 0);
        });
    }
}

#[gpui::test]
fn cmd_slash_uncomments_an_empty_jsx_comment(cx: &mut TestAppContext) {
    let source = "const v = <div>\n  {/* */}\n</div>;";
    let (t, o, mut v) = setup(cx, source.as_bytes());
    file_type(&t, &o, &mut v, "a.tsx");
    let caret = source.find("{/*").unwrap();
    select(&o, &mut v, &[(caret, caret)]);
    v.simulate_keystrokes("cmd-/");
    assert_eq!(
        state(&o, &v),
        (
            "const v = <div>\n  \n</div>;".into(),
            Selection::caret(caret)
        )
    );
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&o, &v).0, source);
}

#[gpui::test]
fn save_cleanup_runs_pending_bracket_navigation_before_mutating(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"f(a);   ");
    select(&o, &mut v, &[(1, 1)]);
    let held = hold_job(&o, &mut v);
    o.update(&mut v, |s, _| {
        let doc = s.documents.get_mut(s.documents.active.unwrap()).unwrap();
        let end = doc.buffer.as_ref().unwrap().len_bytes();
        doc.apply(
            &tempest_text::Transaction::new(
                vec![tempest_text::Change::new(end..end, " ")],
                doc.selections.clone(),
                doc.selections.clone(),
            ),
            tempest_text::EditKind::Isolated,
            Duration::ZERO,
        )
        .unwrap();
        doc.editorconfig = Some(tempest_project::editorconfig::EditorConfig {
            trim_trailing_whitespace: Some(true),
            ..Default::default()
        });
    });
    v.simulate_keystrokes("cmd-| cmd-s");
    assert_eq!(state(&o, &v), ("f(a);".into(), Selection::caret(3)));
    finish_job(&o, &mut v, held);
    assert_eq!(state(&o, &v).1, Selection::caret(3));
}

#[gpui::test]
fn reload_runs_an_already_pending_command_through_the_conflict_dialog(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"f(a);");
    select(&o, &mut v, &[(1, 1)]);
    o.update(&mut v, |s, cx| {
        let id = s.documents.active.unwrap();
        let doc = s.documents.get_mut(id).unwrap();
        doc.syntax.pending_command = Some(PendingCommand {
            id: ActionId::MoveToMatchingBracket.try_into().unwrap(),
            version: doc.version,
            deadline: Duration::MAX,
        });
        s.dialog = Some(crate::state::dialog::Dialog::conflict(
            id,
            "a.ts",
            "a.ts".into(),
            false,
        ));
        s.respond_dialog(crate::state::dialog::Choice::Reload, cx);
        assert_eq!(
            s.documents.active().unwrap().selections.selections[0],
            Selection::caret(3)
        );
        assert!(
            s.documents
                .active()
                .unwrap()
                .syntax
                .pending_command
                .is_none()
        );
    });
    v.run_until_parked();
}

fn identity_io_is_confined(syntax: &str, action_context: &str, commands: &str) -> bool {
    let Some((before, boundary)) = syntax.split_once("\nmod config_identity {\n") else {
        return false;
    };
    let Some((boundary, after)) = boundary.split_once("\n}\n") else {
        return false;
    };
    let compact = |source: &str| {
        source
            .chars()
            .filter(|ch| !ch.is_whitespace())
            .collect::<String>()
    };
    let calls = [
        "canonicalize(",
        "read_link(",
        "metadata(",
        "exists(",
        "is_file(",
        "is_dir(",
        "is_symlink(",
    ];
    let outside = compact(&format!("{before}{after}{action_context}{commands}"));
    !calls.iter().any(|call| outside.contains(call))
        && compact(boundary).matches("canonicalize(").count() == 1
        && boundary.contains("CONFIG_IDENTITY_READS.with")
}

#[test]
fn config_identity_filesystem_calls_are_confined_to_counted_boundary() {
    let syntax = include_str!("../../tempest-syntax/src/lib.rs");
    let foundation = include_str!("foundation.rs");
    let context = foundation
        .split_once("pub(crate) fn action_context(")
        .unwrap()
        .1
        .split_once("pub(crate) fn caret_position(")
        .unwrap()
        .0;
    for commands in [
        include_str!("editor_commands.rs"),
        include_str!("state/syntax.rs"),
        include_str!("reformat.rs"),
    ] {
        assert!(
            identity_io_is_confined(syntax, context, commands),
            "identity filesystem calls must stay inside the counted resolution module"
        );
    }
    let reformat = include_str!("reformat.rs")
        .split_once("fn reformat_action_context(")
        .unwrap()
        .1
        .split_once("fn format_edit(")
        .unwrap()
        .0;
    assert!(
        !reformat.contains("formatter(") && !reformat.contains("prettier_declared("),
        "Reformat action context must use the cached Prettier declaration"
    );
    // Direct filesystem probes must be rejected in every inspected surface.
    for method in [
        "canonicalize",
        "read_link",
        "metadata",
        "exists",
        "is_file",
        "is_dir",
        "is_symlink",
    ] {
        let direct = format!("let _ = path.{method}();");
        assert!(
            !identity_io_is_confined(&format!("{direct}{syntax}"), context, ""),
            "syntax: {method}"
        );
        assert!(
            !identity_io_is_confined(syntax, &format!("{direct}{context}"), ""),
            "context: {method}"
        );
        assert!(
            !identity_io_is_confined(syntax, context, &direct),
            "commands: {method}"
        );
    }
}

#[test]
fn config_identity_counter_covers_filesystem_boundary() {
    let directory = tempfile::tempdir().unwrap();
    let before = tempest_syntax::config_identity_reads();
    let paths = tempest_syntax::CommentConfigPaths::resolve(directory.path());
    assert_eq!(tempest_syntax::config_identity_reads() - before, 3);
    for _ in 0..100 {
        assert!(
            tempest_syntax::comment_tokens_for_path(
                directory.path().join("settings.json"),
                Some(&paths)
            )
            .is_some()
        );
    }
    assert_eq!(tempest_syntax::config_identity_reads() - before, 3);
}

#[gpui::test]
fn save_batch_pending_command_preserves_active_composition(cx: &mut TestAppContext) {
    let (t, o, mut v) = setup(cx, b"f(a);");
    let first = o.read_with(&v, |s, _| s.documents.active.unwrap());
    let second_path = t.path().join("second.ts");
    std::fs::write(&second_path, "active").unwrap();
    o.update(&mut v, |s, cx| s.open_document(second_path, cx));
    v.run_until_parked();
    let second = o.read_with(&v, |s, _| s.documents.active.unwrap());
    v.update(|w, app| o.update(app, |s, cx| s.switch_document(first, w, cx)));
    select(&o, &mut v, &[(1, 1)]);
    let held = hold_job(&o, &mut v);
    o.update(&mut v, |s, _| {
        let doc = s.documents.get_mut(first).unwrap();
        let end = doc.buffer.as_ref().unwrap().len_bytes();
        doc.apply(
            &tempest_text::Transaction::new(
                vec![tempest_text::Change::new(end..end, " ")],
                doc.selections.clone(),
                doc.selections.clone(),
            ),
            tempest_text::EditKind::Isolated,
            Duration::ZERO,
        )
        .unwrap();
    });
    v.simulate_keystrokes("cmd-|");
    v.update(|w, app| o.update(app, |s, cx| s.switch_document(second, w, cx)));
    v.update(|w, app| {
        o.update(app, |s, cx| {
            // Pin the inactive pending slot at the batch callback boundary so
            // tab-switch flushing cannot mask a composition-owner regression.
            let doc = s.documents.get_mut(first).unwrap();
            doc.selections = tempest_text::SelectionSet::caret(1);
            doc.syntax.pending_command = Some(PendingCommand {
                id: ActionId::MoveToMatchingBracket.try_into().unwrap(),
                version: doc.version,
                deadline: Duration::MAX,
            });
            s.replace_and_mark_text_in_range(None, "é", None, w, cx);
            assert!(s.composition().is_some());
            // State at completion of an earlier Save All item, with first still queued.
            s.save_batch = Some(crate::state::documents::SaveBatch {
                pending: std::collections::VecDeque::from([first]),
                purpose: crate::state::documents::SavePurpose::KeepOpen,
            });
            let generation = s.input.composition_generation;
            s.advance_save_batch(cx);
            assert!(
                s.composition().is_some(),
                "saving inactive document discarded active IME"
            );
            assert_eq!(s.documents.active, Some(second));
            assert_eq!(s.input.composition_generation, generation);
            assert_eq!(s.visible_snapshot().unwrap().0.serialize(), "éactive");
            assert_eq!(
                s.documents.get(first).unwrap().selections.selections[0],
                Selection::caret(3)
            );
            s.unmark_text(w, cx);
            assert_eq!(
                s.documents
                    .get(second)
                    .unwrap()
                    .buffer
                    .as_ref()
                    .unwrap()
                    .serialize(),
                "éactive"
            );
        })
    });
    let result = std::thread::spawn(move || held.run()).join().unwrap();
    o.update(&mut v, |s, cx| {
        let doc = s.documents.get_mut(first).unwrap();
        doc.syntax.finish(result, doc.version);
        let ranges = doc.syntax.desired();
        s.request_syntax(first, ranges, cx);
    });
    v.run_until_parked();
}

#[gpui::test]
fn pending_navigation_runs_on_tab_switch_and_inactive_callbacks(cx: &mut TestAppContext) {
    for trigger in ["switch", "tree", "deadline"] {
        let (t, o, mut v) = setup(cx, b"f(a);");
        let first = o.read_with(&v, |s, _| s.documents.active.unwrap());
        let second_path = t.path().join("second.ts");
        std::fs::write(&second_path, "active").unwrap();
        o.update(&mut v, |s, cx| s.open_document(second_path, cx));
        v.run_until_parked();
        let second = o.read_with(&v, |s, _| s.documents.active.unwrap());
        v.update(|w, app| o.update(app, |s, cx| s.switch_document(first, w, cx)));
        select(&o, &mut v, &[(1, 1)]);
        let held = hold_job(&o, &mut v);
        o.update(&mut v, |s, _| {
            let doc = s.documents.get_mut(first).unwrap();
            let end = doc.buffer.as_ref().unwrap().len_bytes();
            doc.apply(
                &tempest_text::Transaction::new(
                    vec![tempest_text::Change::new(end..end, " ")],
                    doc.selections.clone(),
                    doc.selections.clone(),
                ),
                tempest_text::EditKind::Isolated,
                Duration::ZERO,
            )
            .unwrap();
        });
        v.simulate_keystrokes("cmd-|");
        o.read_with(&v, |s, _| {
            assert!(
                s.documents
                    .get(first)
                    .unwrap()
                    .syntax
                    .pending_command
                    .is_some()
            )
        });
        if trigger == "switch" {
            v.update(|w, app| o.update(app, |s, cx| s.switch_document(second, w, cx)));
            o.read_with(&v, |s, _| {
                assert_eq!(
                    s.documents.get(first).unwrap().selections.selections[0],
                    Selection::caret(3),
                    "tab interruption must run before switching"
                )
            });
        } else {
            // Exercise consumers independently of the public tab-switch flush.
            o.update(&mut v, |s, _| {
                let pending = s.documents.get(first).unwrap().syntax.pending_command;
                s.documents.switch(second);
                // Pin the callback precondition independently of the transition flush.
                let doc = s.documents.get_mut(first).unwrap();
                doc.selections = tempest_text::SelectionSet::caret(1);
                doc.syntax.pending_command = pending;
            });
        }
        v.update(|w, app| {
            o.update(app, |s, cx| {
                s.replace_and_mark_text_in_range(None, "é", None, w, cx);
            })
        });
        if trigger == "deadline" {
            v.executor().advance_clock(Duration::from_millis(100));
            v.run_until_parked();
            o.read_with(&v, |s, _| {
                assert_eq!(
                    s.documents.get(first).unwrap().selections.selections[0],
                    Selection::caret(3)
                );
                assert_eq!(s.visible_snapshot().unwrap().0.serialize(), "éactive");
            });
        }
        let result = std::thread::spawn(move || held.run()).join().unwrap();
        o.update(&mut v, |s, cx| {
            let doc = s.documents.get_mut(first).unwrap();
            doc.syntax.finish(result, doc.version);
            let ranges = doc.syntax.desired();
            s.request_syntax(first, ranges, cx);
        });
        v.run_until_parked();
        o.read_with(&v, |s, _| {
            let doc = s.documents.get(first).unwrap();
            assert_eq!(
                doc.selections.selections[0],
                Selection::caret(3),
                "pending command lost when tab deactivated"
            );
            assert!(doc.syntax.pending_command.is_none());
            assert_eq!(s.documents.active, Some(second));
            assert_eq!(s.visible_snapshot().unwrap().0.serialize(), "éactive");
        });
    }
}

#[gpui::test]
fn background_mutation_preserves_picker_composition(cx: &mut TestAppContext) {
    let (t, o, mut v) = setup(cx, b"let x = 1;");
    let first = o.read_with(&v, |s, _| s.documents.active.unwrap());
    let path = t.path().join("second.ts");
    std::fs::write(&path, "active").unwrap();
    o.update(&mut v, |s, cx| s.open_document(path, cx));
    v.run_until_parked();
    v.update(|w, app| {
        o.update(app, |s, cx| {
            s.open_palette(w, cx);
            s.replace_and_mark_text_in_range(None, "é", None, w, cx);
            let generation = s.input.composition_generation;
            let doc = s.documents.get_mut(first).unwrap();
            doc.syntax.pending_command = Some(PendingCommand {
                id: ActionId::ToggleComment.try_into().unwrap(),
                version: doc.version,
                deadline: Duration::MAX,
            });
            s.flush_document_syntax(first, cx);
            assert_eq!(s.input.composition_generation, generation);
            assert!(s.line_input.as_ref().unwrap().composition().is_some());
            assert_eq!(
                s.line_input
                    .as_ref()
                    .unwrap()
                    .visible_snapshot()
                    .0
                    .serialize(),
                "é"
            );
            assert_eq!(
                s.documents
                    .get(first)
                    .unwrap()
                    .buffer
                    .as_ref()
                    .unwrap()
                    .serialize(),
                "// let x = 1;"
            );
            s.unmark_text(w, cx);
            assert_eq!(s.line_input.as_ref().unwrap().text(), "é");
        })
    });
}

#[gpui::test]
fn inactive_syntax_completion_keeps_active_navigation_request(cx: &mut TestAppContext) {
    use crate::state::navigation::{Direction, Location};
    let (t, o, mut v) = setup(cx, b"f(a);");
    let first = o.read_with(&v, |s, _| s.documents.active.unwrap());
    let path = t.path().join("second.ts");
    std::fs::write(&path, "active").unwrap();
    o.update(&mut v, |s, cx| s.open_document(path, cx));
    v.run_until_parked();
    let second = o.read_with(&v, |s, _| s.documents.active.unwrap());
    let target = o.read_with(&v, |s, _| Location::active(&s.documents).unwrap());
    let held = v.update(|w, app| {
        o.update(app, |s, cx| {
            s.switch_document(first, w, cx);
            let origin = Location::active(&s.documents).unwrap();
            s.history.jumped(target.clone(), origin);
            let doc = s.documents.get_mut(first).unwrap();
            doc.selections = tempest_text::SelectionSet::caret(1);
            let held = doc
                .syntax
                .request(
                    tempest_syntax::language_for_path(&doc.path).unwrap(),
                    doc.buffer.as_ref().unwrap().snapshot(),
                    doc.version,
                    vec![0..0],
                )
                .unwrap();
            let end = doc.buffer.as_ref().unwrap().len_bytes();
            doc.apply(
                &tempest_text::Transaction::new(
                    vec![tempest_text::Change::new(end..end, " ")],
                    doc.selections.clone(),
                    doc.selections.clone(),
                ),
                tempest_text::EditKind::Isolated,
                Duration::ZERO,
            )
            .unwrap();
            s.editor_command(ActionId::MoveToMatchingBracket, w, cx);
            assert!(
                s.documents
                    .active()
                    .unwrap()
                    .syntax
                    .pending_command
                    .is_some()
            );
            let pending = s.documents.get(first).unwrap().syntax.pending_command;
            s.navigate_history(Direction::Back, w, cx);
            assert_eq!(s.documents.active, Some(second));
            // Independently exercise completion even when transitions flush correctly.
            let doc = s.documents.get_mut(first).unwrap();
            doc.selections = tempest_text::SelectionSet::caret(1);
            doc.syntax.pending_command = pending;
            held
        })
    });
    let request = o.update(&mut v, |s, _| s.navigation.checkpoint(&s.documents, 42));
    let result = std::thread::spawn(move || held.run()).join().unwrap();
    o.update(&mut v, |s, cx| {
        assert!(s.navigation.current(&request, &s.documents, Some(42)));
        let doc = s.documents.get_mut(first).unwrap();
        doc.syntax.finish(result, doc.version);
        let ranges = doc.syntax.desired();
        s.request_syntax(first, ranges, cx);
    });
    v.run_until_parked();
    o.read_with(&v, |s, _| {
        assert_eq!(s.documents.active, Some(second));
        eprintln!(
            "inactive-completion: first-head={}, active-navigation-current={}",
            s.documents.get(first).unwrap().selections.selections[0].head,
            s.navigation.current(&request, &s.documents, Some(42))
        );
        assert!(
            s.navigation.current(&request, &s.documents, Some(42)),
            "background syntax completion invalidated another document's navigation request"
        );
    });
}

fn check_inactive_window_state(cx: &mut TestAppContext, item: &str) {
    for command in [
        ActionId::MoveToMatchingBracket,
        ActionId::ExpandSelection,
        ActionId::ToggleComment,
        ActionId::ReindentLines,
    ] {
        let (t, o, mut v) = setup(cx, b"f(a);");
        let first = o.read_with(&v, |s, _| s.documents.active.unwrap());
        let path = t.path().join("second.ts");
        std::fs::write(&path, "active active active").unwrap();
        o.update(&mut v, |s, cx| s.open_document(path, cx));
        v.run_until_parked();
        v.update(|w, app| {
            o.update(app, |s, cx| {
                let second = s.documents.active.unwrap();
                match item {
                    "occurrences" => {
                        s.editor_command(ActionId::SelectNextOccurrence, w, cx);
                        s.editor_command(ActionId::SelectNextOccurrence, w, cx);
                        assert!(s.occurrence_session().is_some());
                    }
                    "composition" => s.replace_and_mark_text_in_range(None, "é", None, w, cx),
                    "line_input" => {
                        s.open_palette(w, cx);
                        s.replace_and_mark_text_in_range(None, "é", None, w, cx);
                    }
                    "blink" => {
                        s.freeze_caret_blink_off(cx);
                        assert!(!s.caret_visible(cx));
                    }
                    _ => (),
                }
                let request = s.navigation.checkpoint(&s.documents, 42);
                let generation = s.input.composition_generation;
                let selections = s.documents.active().unwrap().selections.clone();
                let version = s.documents.active().unwrap().version;
                s.input.goal = Some(vec![Some(7)]);
                s.input.selection_cap = Some((second, version, selections.clone()));
                s.documents
                    .active()
                    .unwrap()
                    .viewport
                    .borrow_mut()
                    .reveal_caret = false;
                let doc = s.documents.get_mut(first).unwrap();
                doc.selections = tempest_text::SelectionSet::caret(1);
                doc.viewport.borrow_mut().reveal_caret = false;
                doc.syntax.pending_command = Some(PendingCommand {
                    id: command.try_into().unwrap(),
                    version: doc.version,
                    deadline: Duration::MAX,
                });
                s.flush_document_syntax(first, cx);
                assert_eq!(s.documents.active, Some(second));
                assert_eq!(s.documents.active().unwrap().selections, selections);
                assert_eq!(s.documents.active().unwrap().version, version);
                match item {
                    "navigation" => assert!(
                        s.navigation.current(&request, &s.documents, Some(42)),
                        "{command:?}: navigation cancelled"
                    ),
                    "occurrences" => assert!(
                        s.occurrence_session().is_some(),
                        "{command:?}: occurrence session cleared"
                    ),
                    "composition" => {
                        assert!(s.composition().is_some());
                        assert_eq!(s.input.composition_generation, generation);
                        assert_eq!(
                            s.visible_snapshot().unwrap().0.serialize(),
                            "éactive active active"
                        );
                    }
                    "line_input" => {
                        let line = s.line_input.as_ref().unwrap();
                        assert!(line.composition().is_some());
                        assert_eq!(line.visible_snapshot().0.serialize(), "é");
                        assert_eq!(s.input.composition_generation, generation);
                    }
                    "blink" => assert!(!s.caret_visible(cx), "{command:?}: caret blink restarted"),
                    "reveal" => {
                        assert!(!s.documents.active().unwrap().viewport.borrow().reveal_caret);
                        assert!(
                            !s.documents
                                .get(first)
                                .unwrap()
                                .viewport
                                .borrow()
                                .reveal_caret,
                            "{command:?}: inactive caret reveal changed"
                        );
                    }
                    _ => unreachable!(),
                }
                assert_eq!(s.input.goal, Some(vec![Some(7)]));
                assert_eq!(s.input.selection_cap, Some((second, version, selections)));
                let doc = s.documents.get(first).unwrap();
                assert!(doc.syntax.pending_command.is_none());
                if command == ActionId::MoveToMatchingBracket {
                    assert_eq!(doc.selections.selections[0], Selection::caret(3));
                } else if command == ActionId::ToggleComment {
                    assert_eq!(doc.buffer.as_ref().unwrap().serialize(), "// f(a);");
                    assert!(doc.dirty);
                }
            })
        });
    }
}

#[gpui::test]
fn inactive_commands_preserve_navigation(cx: &mut TestAppContext) {
    check_inactive_window_state(cx, "navigation");
}

#[gpui::test]
fn inactive_commands_preserve_occurrences(cx: &mut TestAppContext) {
    check_inactive_window_state(cx, "occurrences");
}

#[gpui::test]
fn inactive_commands_preserve_composition(cx: &mut TestAppContext) {
    check_inactive_window_state(cx, "composition");
}

#[gpui::test]
fn inactive_commands_preserve_line_input(cx: &mut TestAppContext) {
    check_inactive_window_state(cx, "line_input");
}

#[gpui::test]
fn inactive_commands_preserve_blink(cx: &mut TestAppContext) {
    check_inactive_window_state(cx, "blink");
}

#[gpui::test]
fn inactive_commands_preserve_reveal(cx: &mut TestAppContext) {
    check_inactive_window_state(cx, "reveal");
}

fn check_group_close_flush(cx: &mut TestAppContext, others: bool) {
    let (t, o, mut v) = setup(cx, b"let x = 1;");
    let first = o.read_with(&v, |s, _| s.documents.active.unwrap());
    let keeper = if others {
        let path = t.path().join("keeper.ts");
        std::fs::write(&path, "keep").unwrap();
        o.update(&mut v, |s, cx| s.open_document(path, cx));
        v.run_until_parked();
        let keeper = o.read_with(&v, |s, _| s.documents.active.unwrap());
        v.update(|w, app| o.update(app, |s, cx| s.switch_document(first, w, cx)));
        Some(keeper)
    } else {
        None
    };
    let held = o.update(&mut v, |s, _| {
        let doc = s.documents.get_mut(s.documents.active.unwrap()).unwrap();
        doc.syntax = Default::default();
        doc.syntax
            .request(
                tempest_syntax::language_for_path(&doc.path).unwrap(),
                doc.buffer.as_ref().unwrap().snapshot(),
                doc.version,
                vec![],
            )
            .unwrap()
    });
    v.update(|w, app| {
        o.update(app, |s, cx| {
            s.editor_command(ActionId::ToggleComment, w, cx);
            assert!(
                s.documents
                    .active()
                    .unwrap()
                    .syntax
                    .pending_command
                    .is_some()
            );
            assert!(!s.documents.active().unwrap().dirty);
            s.tab_menu_target = keeper;
            s.close_group_action(others, cx);
            eprintln!(
                "close-group: tabs={}, dialog={}",
                s.documents.tabs.len(),
                s.dialog.is_some()
            );
            assert!(
                s.dialog.is_some(),
                "pending comment was discarded before the dirty decision"
            );
        })
    });
    drop(held);
}

#[gpui::test]
fn close_group_flushes_before_dirty_decision(cx: &mut TestAppContext) {
    check_group_close_flush(cx, false);
}
#[gpui::test]
fn close_others_flushes_before_dirty_decision(cx: &mut TestAppContext) {
    check_group_close_flush(cx, true);
}

#[gpui::test]
fn history_switch_flushes_origin_before_activation(cx: &mut TestAppContext) {
    use crate::state::navigation::{Direction, Location};
    let (t, o, mut v) = setup(cx, b"f(a);");
    let first = o.read_with(&v, |s, _| s.documents.active.unwrap());
    let target = o.read_with(&v, |s, _| Location::active(&s.documents).unwrap());
    let path = t.path().join("second.ts");
    std::fs::write(&path, "g(b);").unwrap();
    o.update(&mut v, |s, cx| s.open_document(path, cx));
    v.run_until_parked();
    let second = o.read_with(&v, |s, _| s.documents.active.unwrap());
    let held = o.update(&mut v, |s, _| {
        let origin = Location::active(&s.documents).unwrap();
        s.history.jumped(target.clone(), origin);
        let doc = s.documents.get_mut(second).unwrap();
        doc.selections = tempest_text::SelectionSet::caret(1);
        doc.syntax = Default::default();
        doc.syntax
            .request(
                tempest_syntax::language_for_path(&doc.path).unwrap(),
                doc.buffer.as_ref().unwrap().snapshot(),
                doc.version,
                vec![],
            )
            .unwrap()
    });
    v.update(|w, app| {
        o.update(app, |s, cx| {
            s.editor_command(ActionId::MoveToMatchingBracket, w, cx);
            assert!(
                s.documents
                    .active()
                    .unwrap()
                    .syntax
                    .pending_command
                    .is_some()
            );
            s.documents
                .get(second)
                .unwrap()
                .viewport
                .borrow_mut()
                .reveal_caret = false;
            s.navigate_history(Direction::Back, w, cx);
            assert_eq!(s.documents.active, Some(first));
            let doc = s.documents.get(second).unwrap();
            eprintln!(
                "history-switch: head={}, pending={}",
                doc.selections.selections[0].head,
                doc.syntax.pending_command.is_some()
            );
            assert_eq!(
                doc.selections.selections[0],
                Selection::caret(3),
                "origin pending command did not run at tab-switch flush"
            );
            assert!(
                doc.viewport.borrow().reveal_caret,
                "history did not finalize the origin window state"
            );
        })
    });
    drop(held);
}

#[gpui::test]
fn history_without_a_target_flushes_pending_window_state(cx: &mut TestAppContext) {
    use crate::state::navigation::Direction;
    for direction in [Some(Direction::Back), Some(Direction::Forward), None] {
        let (_t, o, mut v) = setup(cx, b"f(a);");
        select(&o, &mut v, &[(1, 1)]);
        o.update(&mut v, |s, _| {
            s.documents
                .get_mut(s.documents.active.unwrap())
                .unwrap()
                .syntax = Default::default()
        });
        let held = hold_job(&o, &mut v);
        v.update(|w, app| {
            o.update(app, |s, cx| {
                s.editor_command(ActionId::MoveToMatchingBracket, w, cx);
                let id = s.documents.active.unwrap();
                let doc = s.documents.get(id).unwrap();
                assert!(doc.syntax.pending_command.is_some());
                doc.viewport.borrow_mut().reveal_caret = false;
                assert!(s.history.target(Direction::Back).is_none());
                assert!(s.history.target(Direction::Forward).is_none());
                assert!(s.history.edit_target().is_none());
                s.navigate_location(direction, cx);
                let doc = s.documents.get(id).unwrap();
                assert_eq!(s.documents.active, Some(id));
                assert!(doc.syntax.pending_command.is_none());
                assert_eq!(doc.selections.selections[0], Selection::caret(3));
                assert!(
                    doc.viewport.borrow().reveal_caret,
                    "history with no target did not finalize window state"
                );
            })
        });
        drop(held);
    }
}

#[gpui::test]
fn active_save_flush_resets_the_vertical_goal(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"f(aaaaaa,\nbb\n);\n");
    select(&o, &mut v, &[(8, 8)]);
    o.update(&mut v, |s, _| {
        s.documents
            .get_mut(s.documents.active.unwrap())
            .unwrap()
            .syntax = Default::default()
    });
    let held = hold_job(&o, &mut v);
    v.update(|w, app| {
        o.update(app, |s, cx| {
            s.editor_command(ActionId::MoveDown, w, cx);
            assert_eq!(s.input.goal, Some(vec![Some(8)]));
            s.editor_command(ActionId::MoveToMatchingBracket, w, cx);
            assert!(
                s.documents
                    .active()
                    .unwrap()
                    .syntax
                    .pending_command
                    .is_some()
            );
            assert!(s.start_save(s.documents.active.unwrap(), false, false, cx));
            assert_eq!(
                s.documents.active().unwrap().selections.selections[0],
                Selection::caret(13)
            );
            s.editor_command(ActionId::MoveUp, w, cx);
            assert_eq!(
                s.documents.active().unwrap().selections.selections[0],
                Selection::caret(10),
                "Up reused the column from before the structural jump"
            );
        })
    });
    drop(held);
}

fn check_active_tab_flush(cx: &mut TestAppContext, switcher: bool) {
    let (_t, o, mut v) = setup(cx, b"f(aaaaaa,\nbb\n);\n");
    select(&o, &mut v, &[(8, 8)]);
    o.update(&mut v, |s, _| {
        s.documents
            .get_mut(s.documents.active.unwrap())
            .unwrap()
            .syntax = Default::default()
    });
    let held = hold_job(&o, &mut v);
    v.update(|w, app| {
        o.update(app, |s, cx| {
            let id = s.documents.active.unwrap();
            s.editor_command(ActionId::MoveToMatchingBracket, w, cx);
            if switcher {
                s.open_tab_switcher(true, w, cx);
            }
            let doc = s.documents.get_mut(id).unwrap();
            assert!(doc.syntax.pending_command.is_some());
            doc.viewport.borrow_mut().reveal_caret = false;
            s.freeze_caret_blink_off(cx);
            assert!(!s.caret_visible(cx));
            if switcher {
                assert!(s.popup_key(
                    &gpui::KeyDownEvent {
                        keystroke: gpui::Keystroke::parse("enter").unwrap(),
                        is_held: false,
                        prefer_character_input: false,
                    },
                    w,
                    cx,
                ));
                assert!(s.popup.is_none());
            } else {
                s.switch_document(id, w, cx);
            }
            let doc = s.documents.get(id).unwrap();
            assert_eq!(s.documents.active, Some(id));
            assert!(doc.syntax.pending_command.is_none());
            assert_eq!(doc.selections.selections[0], Selection::caret(13));
            assert!(doc.viewport.borrow().reveal_caret, "caret was not revealed");
            assert!(s.caret_visible(cx), "caret blink was not reset");
        })
    });
    drop(held);
}

#[gpui::test]
fn switching_to_the_active_tab_flushes_window_state(cx: &mut TestAppContext) {
    check_active_tab_flush(cx, false);
}

#[gpui::test]
fn accepting_the_active_tab_in_the_switcher_flushes_window_state(cx: &mut TestAppContext) {
    check_active_tab_flush(cx, true);
}

#[gpui::test]
fn active_lifecycle_flush_reveals_and_resets_the_caret(cx: &mut TestAppContext) {
    use crate::state::{
        dialog::Choice,
        navigation::{Direction, Location},
    };
    for boundary in [
        "save",
        "save_all",
        "open",
        "history",
        "close",
        "close_group",
        "quit",
    ] {
        let (_t, o, mut v) = setup(cx, b"f(a);");
        select(&o, &mut v, &[(1, 1)]);
        o.update(&mut v, |s, _| {
            s.documents
                .get_mut(s.documents.active.unwrap())
                .unwrap()
                .syntax = Default::default()
        });
        let held = hold_job(&o, &mut v);
        v.update(|w, app| {
            o.update(app, |s, cx| {
                s.editor_command(ActionId::MoveToMatchingBracket, w, cx);
                let id = s.documents.active.unwrap();
                let doc = s.documents.get_mut(id).unwrap();
                assert!(doc.syntax.pending_command.is_some());
                doc.viewport.borrow_mut().reveal_caret = false;
                doc.dirty = true; // Keep close and quit at their cancellable dialog boundary.
                s.freeze_caret_blink_off(cx);
                assert!(!s.caret_visible(cx));
                match boundary {
                    "save" => s.save_document(id, cx),
                    "save_all" => s.save_all(cx),
                    "open" => s.open_document(s.documents.get(id).unwrap().path.clone(), cx),
                    "history" => {
                        let mut target = Location::active(&s.documents).unwrap();
                        let origin = target.clone();
                        target.byte = 0;
                        s.history.jumped(target, origin);
                        s.navigate_location(Some(Direction::Back), cx);
                        assert_eq!(s.history.target(Direction::Forward).unwrap().byte, 3);
                    }
                    "close" => s.close_document(id, cx),
                    "close_group" => s.request_close_targets(vec![id], cx),
                    "quit" => s.request_quit(cx),
                    _ => unreachable!(),
                }
                assert!(
                    s.documents.get(id).unwrap().viewport.borrow().reveal_caret,
                    "{boundary}: caret was not revealed"
                );
                assert!(s.caret_visible(cx), "{boundary}: caret blink was not reset");
                if matches!(boundary, "close" | "close_group" | "quit") {
                    assert!(s.dialog.is_some());
                    s.respond_dialog(Choice::Cancel, cx);
                    assert_eq!(s.documents.active, Some(id));
                }
            })
        });
        drop(held);
    }
}

#[gpui::test]
fn active_save_flush_clears_the_occurrence_session(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"f(a);");
    select(&o, &mut v, &[(1, 1)]);
    o.update(&mut v, |s, _| {
        s.documents
            .get_mut(s.documents.active.unwrap())
            .unwrap()
            .syntax = Default::default()
    });
    let held = hold_job(&o, &mut v);
    v.update(|w, app| {
        o.update(app, |s, cx| {
            s.editor_command(ActionId::MoveToMatchingBracket, w, cx);
            let doc = s.documents.get_mut(s.documents.active.unwrap()).unwrap();
            doc.selections = tempest_text::SelectionSet {
                selections: vec![Selection { anchor: 0, head: 1 }],
            };
            let session = crate::state::occurrences::Session::start(
                doc.buffer.as_ref().unwrap(),
                &mut doc.selections,
            )
            .unwrap();
            s.occurrences = Some((doc.id, doc.version, doc.selections.clone(), session));
            assert!(s.occurrence_session().is_some());
            s.save_document(s.documents.active.unwrap(), cx);
            assert!(
                s.occurrences.is_none(),
                "save left the old occurrence session behind"
            );
        })
    });
    drop(held);
}

#[gpui::test]
fn save_completion_keeps_the_pending_command_until_input(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"f(aaaaaa,\nbb\n);\n");
    select(&o, &mut v, &[(8, 8)]);
    o.update(&mut v, |s, _| {
        s.documents
            .get_mut(s.documents.active.unwrap())
            .unwrap()
            .syntax = Default::default()
    });
    let held = hold_job(&o, &mut v);
    v.update(|w, app| {
        o.update(app, |s, cx| {
            s.save_document(s.documents.active.unwrap(), cx);
            s.editor_command(ActionId::MoveDown, w, cx);
            assert_eq!(s.input.goal, Some(vec![Some(8)]));
            s.editor_command(ActionId::MoveToMatchingBracket, w, cx);
            assert!(
                s.documents
                    .active()
                    .unwrap()
                    .syntax
                    .pending_command
                    .is_some()
            );
        })
    });
    v.run_until_parked();
    v.update(|w, app| {
        o.update(app, |s, cx| {
            let doc = s.documents.active().unwrap();
            assert!(doc.file.is_some(), "save completion has not arrived");
            assert!(
                doc.syntax.pending_command.is_some(),
                "save completion ended the syntax wait"
            );
            assert_eq!(doc.selections.selections[0], Selection::caret(12));
            s.editor_command(ActionId::MoveUp, w, cx);
            assert_eq!(
                s.documents.active().unwrap().selections.selections[0],
                Selection::caret(10)
            );
            assert!(
                s.documents
                    .active()
                    .unwrap()
                    .syntax
                    .pending_command
                    .is_none()
            );
        })
    });
    drop(held);
}

#[gpui::test]
fn save_completion_preserves_expansion_for_shrink(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"g(alpha);");
    select(&o, &mut v, &[(4, 4)]);
    v.update(|w, app| {
        o.update(app, |s, cx| {
            s.save_document(s.documents.active.unwrap(), cx);
            s.editor_command(ActionId::ExpandSelection, w, cx);
            s.editor_command(ActionId::ExpandSelection, w, cx);
        })
    });
    assert_eq!(selected(&o, &v), "(alpha)");
    v.run_until_parked();
    o.read_with(&v, |s, _| {
        assert!(s.documents.active().unwrap().file.is_some())
    });
    v.simulate_keystrokes("ctrl-shift-left");
    assert_eq!(selected(&o, &v), "alpha");
}

#[gpui::test]
fn cancelled_quit_preserves_expansion_in_every_tab(cx: &mut TestAppContext) {
    let (t, o, mut v) = setup(cx, b"g(alpha);");
    let first = o.read_with(&v, |s, _| s.documents.active.unwrap());
    let path = t.path().join("second.ts");
    std::fs::write(&path, "g(alpha);").unwrap();
    o.update(&mut v, |s, cx| s.open_document(path, cx));
    v.run_until_parked();
    o.update(&mut v, |s, cx| {
        // Build both stacks at the dialog boundary, independently of tab-switch policy.
        for doc in &mut s.documents.tabs {
            doc.selections = tempest_text::SelectionSet::caret(4);
            for _ in 0..2 {
                doc.run_syntax_command(
                    ActionId::ExpandSelection.try_into().unwrap(),
                    &s.settings,
                    None,
                    Duration::ZERO,
                );
            }
            assert_eq!(
                doc.selections.selections[0],
                Selection { anchor: 1, head: 8 }
            );
        }
        s.documents.get_mut(first).unwrap().dirty = true;
        s.request_quit(cx);
        assert!(s.quit_dialog_visible());
        s.respond_dialog(crate::state::dialog::Choice::Cancel, cx);
        for doc in &mut s.documents.tabs {
            doc.run_syntax_command(
                ActionId::ShrinkSelection.try_into().unwrap(),
                &s.settings,
                None,
                Duration::ZERO,
            );
            assert_eq!(
                doc.selections.selections[0],
                Selection { anchor: 2, head: 7 },
                "cancelled quit cleared expansion in {}",
                doc.name()
            );
        }
    });
}

#[gpui::test]
fn reload_completion_flushes_active_window_state_before_replacing_text(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"f(a);");
    o.update(&mut v, |s, cx| {
        let id = s.documents.active.unwrap();
        s.dialog = Some(crate::state::dialog::Dialog::conflict(
            id,
            "a.ts",
            "a.ts".into(),
            false,
        ));
        s.respond_dialog(crate::state::dialog::Choice::Reload, cx);
        let doc = s.documents.get_mut(id).unwrap();
        assert!(doc.file.is_none(), "reload must still be in flight");
        doc.selections = tempest_text::SelectionSet::caret(1);
        doc.syntax.pending_command = Some(PendingCommand {
            id: ActionId::MoveToMatchingBracket.try_into().unwrap(),
            version: doc.version,
            deadline: Duration::MAX,
        });
        s.input.goal = Some(vec![Some(8)]);
    });
    v.run_until_parked();
    o.read_with(&v, |s, _| {
        assert!(s.documents.active().unwrap().file.is_some());
        assert!(
            s.documents
                .active()
                .unwrap()
                .syntax
                .pending_command
                .is_none()
        );
        assert_eq!(
            s.input.goal, None,
            "reload completion skipped active command finalization"
        );
    });
}

#[gpui::test]
fn document_preparation_preserves_expansion_unless_a_command_changes_selections(
    cx: &mut TestAppContext,
) {
    for command in [
        None,
        Some(ActionId::MoveToMatchingBracket),
        Some(ActionId::ExpandSelection),
    ] {
        let (_t, o, mut v) = setup(cx, b"alpha");
        select(&o, &mut v, &[(2, 2)]);
        o.update(&mut v, |s, cx| {
            s.run_editor_command(ActionId::ExpandSelection, cx);
            let id = s.documents.active.unwrap();
            let doc = s.documents.get_mut(id).unwrap();
            doc.syntax.pending_command = command.map(|id| PendingCommand {
                id: id.try_into().unwrap(),
                version: doc.version,
                deadline: Duration::MAX,
            });
            s.documents.prepare_document(id);
            s.run_editor_command(ActionId::ShrinkSelection, cx);
            assert_eq!(
                s.documents.active().unwrap().selections.selections[0],
                Selection::caret(2),
                "{command:?}"
            );
        });
    }
}

#[gpui::test]
fn document_preparation_clears_expansion_after_pending_navigation(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"g(alpha);");
    select(&o, &mut v, &[(4, 4)]);
    o.update(&mut v, |s, cx| {
        s.run_editor_command(ActionId::ExpandSelection, cx);
        let id = s.documents.active.unwrap();
        let doc = s.documents.get_mut(id).unwrap();
        let expanded = doc.selections.clone();
        doc.syntax.pending_command = Some(PendingCommand {
            id: ActionId::MoveToMatchingBracket.try_into().unwrap(),
            version: doc.version,
            deadline: Duration::MAX,
        });
        s.documents.prepare_document(id);
        let doc = s.documents.get_mut(id).unwrap();
        assert_ne!(doc.selections, expanded);
        // Returning to the old range must not resurrect the interrupted stack.
        doc.selections = expanded.clone();
        doc.syntax
            .expansion
            .shrink(&mut doc.selections, doc.version);
        assert_eq!(doc.selections, expanded);
    });
}

#[gpui::test]
fn non_syntax_actions_cannot_enter_the_pending_command_slot(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"f(a);");
    o.update(&mut v, |s, _| {
        s.documents
            .get_mut(s.documents.active.unwrap())
            .unwrap()
            .syntax = Default::default()
    });
    let held = hold_job(&o, &mut v);
    o.update(&mut v, |s, cx| {
        assert!(!s.defer_syntax_command(ActionId::DeleteLine, cx));
        assert!(
            s.documents
                .active()
                .unwrap()
                .syntax
                .pending_command
                .is_none()
        );
    });
    drop(held);
}

const MEMBER_SOURCE: &str = "function first() {}\nfunction second() {}\nfunction third() {}";

#[gpui::test]
fn member_navigation_default_keys_go_in_both_directions(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, MEMBER_SOURCE.as_bytes());
    let first = MEMBER_SOURCE.find("first").unwrap();
    let second = MEMBER_SOURCE.find("second").unwrap();
    select(&o, &mut v, &[(first, first)]);
    v.simulate_keystrokes("ctrl-shift-down");
    assert_eq!(state(&o, &v).1, Selection::caret(second));
    v.simulate_keystrokes("ctrl-shift-up");
    assert_eq!(state(&o, &v).1, Selection::caret(first));
}

#[gpui::test]
fn member_navigation_carets_move_independently_and_merge(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, MEMBER_SOURCE.as_bytes());
    let first = MEMBER_SOURCE.find("first").unwrap();
    let second = MEMBER_SOURCE.find("second").unwrap();
    let third = MEMBER_SOURCE.find("third").unwrap();
    select(&o, &mut v, &[(first, first), (second, second)]);
    v.simulate_keystrokes("ctrl-shift-down");
    o.read_with(&v, |s, _| {
        assert_eq!(
            s.documents.active().unwrap().selections.selections,
            vec![Selection::caret(second), Selection::caret(third)]
        );
    });
    v.simulate_keystrokes("ctrl-shift-down");
    o.read_with(&v, |s, _| {
        assert_eq!(
            s.documents.active().unwrap().selections.selections,
            vec![Selection::caret(third)]
        );
    });
}

#[gpui::test]
fn member_navigation_selecting_actions_keep_the_anchor(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, MEMBER_SOURCE.as_bytes());
    let first = MEMBER_SOURCE.find("first").unwrap();
    let second = MEMBER_SOURCE.find("second").unwrap();
    let anchor = first + 1;
    select(&o, &mut v, &[(anchor, first)]);
    for (title, head) in [
        ("Select to Next Member", second),
        ("Select to Previous Member", first),
    ] {
        v.simulate_keystrokes("cmd-shift-p");
        v.simulate_input(title);
        v.simulate_keystrokes("enter");
        v.update(|window, app| window.simulate_next_frame(app));
        v.run_until_parked();
        assert_eq!(state(&o, &v).1, Selection { anchor, head });
    }
}

#[gpui::test]
fn member_navigation_works_without_a_language_server(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, MEMBER_SOURCE.as_bytes());
    o.read_with(&v, |s, _| assert!(!s.action_context().server_ready));
    v.simulate_keystrokes("ctrl-shift-down");
    assert_eq!(
        state(&o, &v).1,
        Selection::caret(MEMBER_SOURCE.find("first").unwrap())
    );
}

#[gpui::test]
fn member_navigation_leaves_plain_text_caret_in_place(cx: &mut TestAppContext) {
    let (t, o, mut v) = setup(cx, MEMBER_SOURCE.as_bytes());
    file_type(&t, &o, &mut v, "a.txt");
    select(&o, &mut v, &[(3, 3)]);
    v.simulate_keystrokes("ctrl-shift-down ctrl-shift-up");
    assert_eq!(state(&o, &v).1, Selection::caret(3));
}

#[gpui::test]
fn member_navigation_waits_for_a_fresh_tree_after_an_edit(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, MEMBER_SOURCE.as_bytes());
    let first = MEMBER_SOURCE.find("first").unwrap();
    let second = MEMBER_SOURCE.find("second").unwrap();
    select(&o, &mut v, &[(first, first)]);
    let held = hold_job(&o, &mut v);
    v.simulate_keystrokes("x ctrl-shift-down");
    assert_eq!(state(&o, &v).1, Selection::caret(first + 1));
    o.read_with(&v, |s, _| {
        let doc = s.documents.active().unwrap();
        let pending = doc.syntax.pending_command.unwrap();
        assert_eq!(ActionId::from(pending.id).spec().identifier, "NextMember");
        assert_eq!(pending.version, doc.version);
        assert!(doc.syntax.tree(doc.version).is_none());
    });
    finish_job(&o, &mut v, held);
    assert_eq!(state(&o, &v).1, Selection::caret(second + 1));
}

#[gpui::test]
fn member_navigation_leaves_caret_at_last_member(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, MEMBER_SOURCE.as_bytes());
    let third = MEMBER_SOURCE.find("third").unwrap();
    select(&o, &mut v, &[(third, third)]);
    v.simulate_keystrokes("ctrl-shift-down");
    assert_eq!(state(&o, &v).1, Selection::caret(third));
}

fn assert_outward_block_keystrokes(
    cx: &mut TestAppContext,
    source: &str,
    initial: Selection,
    steps: &[(&str, Selection)],
) {
    let (t, o, mut v) = setup(cx, source.as_bytes());
    for plain in [false, true] {
        if plain {
            file_type(&t, &o, &mut v, "a.txt");
        }
        select(&o, &mut v, &[(initial.anchor, initial.head)]);
        o.read_with(&v, |s, _| {
            let doc = s.documents.active().unwrap();
            assert_eq!(doc.syntax.tree(doc.version).is_none(), plain);
        });
        for &(key, expected) in steps {
            v.simulate_keystrokes(key);
            assert_eq!(
                state(&o, &v),
                (source.into(), expected),
                "{key}, plain={plain}"
            );
        }
    }
}

#[gpui::test]
fn outward_block_start_repeats_to_the_outer_opener(cx: &mut TestAppContext) {
    let source = "function f() { if (ok) { call(); } }";
    assert_outward_block_keystrokes(
        cx,
        source,
        Selection::caret(source.find("call").unwrap()),
        &[
            ("ctrl-alt-[", Selection::caret(source.rfind('{').unwrap())),
            ("ctrl-alt-[", Selection::caret(source.find('{').unwrap())),
        ],
    );
}

#[gpui::test]
fn outward_block_end_repeats_to_the_outer_closer(cx: &mut TestAppContext) {
    let source = "function f() { if (ok) { call(); } }";
    assert_outward_block_keystrokes(
        cx,
        source,
        Selection::caret(source.find("call").unwrap()),
        &[
            ("ctrl-alt-]", Selection::caret(source.find('}').unwrap())),
            ("ctrl-alt-]", Selection::caret(source.rfind('}').unwrap())),
        ],
    );
}

#[gpui::test]
fn outward_block_movement_stops_at_the_outermost_pair(cx: &mut TestAppContext) {
    let source = "function f() { call(); }";
    let start = Selection::caret(source.find('{').unwrap());
    let end = Selection::caret(source.find('}').unwrap());
    assert_outward_block_keystrokes(
        cx,
        source,
        start,
        &[
            ("ctrl-alt-[", start),
            ("ctrl-alt-]", end),
            ("ctrl-alt-]", end),
        ],
    );
}

#[gpui::test]
fn outward_block_start_skips_an_adjacent_sibling(cx: &mut TestAppContext) {
    let source = "function f() {{a()}{b()}}";
    assert_outward_block_keystrokes(
        cx,
        source,
        Selection::caret(source.find("b()").unwrap()),
        &[
            ("ctrl-alt-[", Selection::caret(source.rfind('{').unwrap())),
            ("ctrl-alt-[", Selection::caret(source.find('{').unwrap())),
        ],
    );
}

#[gpui::test]
fn outward_block_start_selection_keeps_its_anchor(cx: &mut TestAppContext) {
    let source = "function f() { if (ok) { call(); } }";
    let anchor = source.find("call").unwrap() + 4;
    assert_outward_block_keystrokes(
        cx,
        source,
        Selection {
            anchor,
            head: anchor - 4,
        },
        &[
            (
                "ctrl-alt-{",
                Selection {
                    anchor,
                    head: source.rfind('{').unwrap(),
                },
            ),
            (
                "ctrl-alt-{",
                Selection {
                    anchor,
                    head: source.find('{').unwrap(),
                },
            ),
        ],
    );
}

#[gpui::test]
fn outward_block_end_selection_keeps_its_anchor(cx: &mut TestAppContext) {
    let source = "function f() { if (ok) { call(); } }";
    let anchor = source.find("call").unwrap();
    assert_outward_block_keystrokes(
        cx,
        source,
        Selection {
            anchor,
            head: anchor + 4,
        },
        &[
            (
                "ctrl-alt-}",
                Selection {
                    anchor,
                    head: source.find('}').unwrap(),
                },
            ),
            (
                "ctrl-alt-}",
                Selection {
                    anchor,
                    head: source.rfind('}').unwrap(),
                },
            ),
        ],
    );
}

#[gpui::test]
fn outward_block_navigation_also_binds_matching_bracket_to_shift_cmd_m(cx: &mut TestAppContext) {
    assert_outward_block_keystrokes(
        cx,
        "g(alpha);",
        Selection::caret(1),
        &[
            ("shift-cmd-m", Selection::caret(7)),
            ("shift-cmd-m", Selection::caret(1)),
        ],
    );
}

#[gpui::test]
fn complete_statement_closes_a_call_in_one_undo_step(cx: &mut TestAppContext) {
    let source = "foo(a, b";
    let (_temp, owner, mut v) = setup(cx, source.as_bytes());
    select(&owner, &mut v, &[(source.len(), source.len())]);
    v.simulate_keystrokes("shift-cmd-enter");
    v.run_until_parked();
    assert_eq!(
        state(&owner, &v),
        ("foo(a, b);\n".into(), Selection::caret(11))
    );
    v.simulate_keystrokes("cmd-z");
    assert_eq!(
        state(&owner, &v),
        (source.into(), Selection::caret(source.len()))
    );
}

#[gpui::test]
fn complete_statement_opens_an_indented_block(cx: &mut TestAppContext) {
    let source = "if (x > 1";
    let (_temp, owner, mut v) = setup(cx, source.as_bytes());
    owner.update(&mut v, |view, cx| {
        view.apply_settings(
            Ok(crate::state::settings::Settings {
                tab_size: 2,
                ..Default::default()
            }),
            cx,
        );
    });
    select(&owner, &mut v, &[(source.len(), source.len())]);
    v.simulate_keystrokes("shift-cmd-enter");
    v.run_until_parked();
    assert_eq!(
        state(&owner, &v),
        ("if (x > 1) {\n  \n}".into(), Selection::caret(15))
    );
}

#[gpui::test]
fn complete_statement_at_two_carets_is_one_undo_step(cx: &mut TestAppContext) {
    let source = "foo(a);\nbar(b);";
    let (_temp, owner, mut v) = setup(cx, source.as_bytes());
    select(&owner, &mut v, &[(6, 6), (14, 14)]);
    v.simulate_keystrokes("shift-cmd-enter");
    v.run_until_parked();
    assert_eq!(state(&owner, &v).0, "foo(a);\n\nbar(b);\n");
    owner.read_with(&v, |view, _| {
        assert_eq!(
            view.documents.active().unwrap().selections.selections,
            [Selection::caret(8), Selection::caret(17)]
        );
    });
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&owner, &v).0, source);
    owner.read_with(&v, |view, _| {
        assert_eq!(
            view.documents.active().unwrap().selections.selections,
            [Selection::caret(6), Selection::caret(14)]
        );
    });
}

#[gpui::test]
fn complete_statement_waits_for_a_fresh_tree_after_typing(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"foo(a, ");
    select(&owner, &mut v, &[(7, 7)]);
    let held = hold_job(&owner, &mut v);
    v.simulate_keystrokes("b shift-cmd-enter");
    assert_eq!(state(&owner, &v), ("foo(a, b".into(), Selection::caret(8)));
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        let pending = doc.syntax.pending_command.unwrap();
        assert_eq!(
            ActionId::from(pending.id).spec().identifier,
            "CompleteStatement"
        );
        assert_eq!(pending.version, doc.version);
        assert!(doc.syntax.tree(doc.version).is_none());
    });
    finish_job(&owner, &mut v, held);
    assert_eq!(
        state(&owner, &v),
        ("foo(a, b);\n".into(), Selection::caret(11))
    );
}

#[gpui::test]
fn complete_statement_opens_a_line_below_in_plain_text(cx: &mut TestAppContext) {
    let (temp, owner, mut v) = setup(cx, b"alpha\nbeta");
    file_type(&temp, &owner, &mut v, "a.txt");
    select(&owner, &mut v, &[(1, 1)]);
    v.simulate_keystrokes("shift-cmd-enter");
    assert_eq!(
        state(&owner, &v),
        ("alpha\n\nbeta".into(), Selection::caret(6))
    );
}

#[gpui::test]
fn complete_statement_does_not_edit_javascript_at_the_parse_deadline(cx: &mut TestAppContext) {
    let (temp, owner, mut v) = setup(cx, b"foo(a, ");
    file_type(&temp, &owner, &mut v, "a.js");
    select(&owner, &mut v, &[(7, 7)]);
    let held = hold_job(&owner, &mut v);
    v.simulate_keystrokes("b shift-cmd-enter");
    owner.read_with(&v, |view, _| {
        assert!(
            view.documents
                .active()
                .unwrap()
                .syntax
                .pending_command
                .is_some()
        );
    });
    v.executor().advance_clock(Duration::from_millis(100));
    v.run_until_parked();
    assert_eq!(state(&owner, &v), ("foo(a, b".into(), Selection::caret(8)));
    owner.read_with(&v, |view, _| {
        assert!(
            view.documents
                .active()
                .unwrap()
                .syntax
                .pending_command
                .is_none()
        );
    });
    finish_job(&owner, &mut v, held);
    assert_eq!(state(&owner, &v).0, "foo(a, b");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&owner, &v).0, "foo(a, ");
}

#[gpui::test]
fn complete_statement_keeps_a_read_only_document_unchanged(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"foo(a");
    select(&owner, &mut v, &[(5, 5)]);
    owner.update(&mut v, |view, cx| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        doc.read_only_reason = Some("locked".into());
        cx.notify();
    });
    v.run_until_parked();
    v.simulate_keystrokes("shift-cmd-enter");
    assert_eq!(state(&owner, &v), ("foo(a".into(), Selection::caret(5)));
    owner.read_with(&v, |view, _| {
        assert!(!view.documents.active().unwrap().history.can_undo());
    });
}

#[gpui::test]
fn complete_statement_opens_a_line_below_in_parsed_json(cx: &mut TestAppContext) {
    let source = "{\n  \"value\": 1\n}";
    let (temp, owner, mut v) = setup(cx, source.as_bytes());
    file_type(&temp, &owner, &mut v, "config.json");
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        assert!(doc.syntax.tree(doc.version).is_some());
    });
    let caret = source.find('1').unwrap() + 1;
    select(&owner, &mut v, &[(caret, caret)]);
    v.simulate_keystrokes("shift-cmd-enter");
    v.run_until_parked();
    assert_eq!(
        state(&owner, &v),
        (
            "{\n  \"value\": 1\n  \n}".into(),
            Selection::caret(caret + 3)
        )
    );
}

#[gpui::test]
fn complete_statement_keeps_the_new_line_on_a_folded_header_visible(cx: &mut TestAppContext) {
    let source = "if (x) {\n  work();\n}\n";
    let (_temp, owner, mut v) = setup(cx, source.as_bytes());
    select(&owner, &mut v, &[(5, 5)]);
    v.update(|window, app| {
        owner.update(app, |view, cx| {
            view.editor_command(ActionId::Fold, window, cx)
        })
    });
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert_eq!(view.documents.active().unwrap().folds.len(), 1)
    });
    v.simulate_keystrokes("shift-cmd-enter");
    v.run_until_parked();
    assert_eq!(
        state(&owner, &v),
        (
            "if (x) {\n    \n  work();\n}\n".into(),
            Selection::caret(13)
        )
    );
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        let map = view.visible_display_map(None).unwrap();
        let row = doc
            .buffer
            .as_ref()
            .unwrap()
            .byte_to_line(doc.selections.selections[0].head);
        assert!(!map.is_hidden(row));
    });
}

#[gpui::test]
fn complete_statement_undoes_apart_from_the_typing_around_it_and_redoes(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"foo(a, ");
    select(&owner, &mut v, &[(7, 7)]);
    v.simulate_keystrokes("b shift-cmd-enter");
    v.run_until_parked();
    assert_eq!(
        state(&owner, &v),
        ("foo(a, b);\n".into(), Selection::caret(11))
    );
    v.simulate_input("c");
    v.run_until_parked();
    assert_eq!(state(&owner, &v).0, "foo(a, b);\nc");
    for (keys, text, caret) in [
        ("cmd-z", "foo(a, b);\n", 11),
        ("cmd-z", "foo(a, b", 8),
        ("cmd-z", "foo(a, ", 7),
        ("shift-cmd-z", "foo(a, b", 8),
        ("shift-cmd-z", "foo(a, b);\n", 11),
        ("shift-cmd-z", "foo(a, b);\nc", 12),
    ] {
        v.simulate_keystrokes(keys);
        v.run_until_parked();
        assert_eq!(
            state(&owner, &v),
            (text.into(), Selection::caret(caret)),
            "{keys} -> {text:?}"
        );
    }
}

#[gpui::test]
fn a_javascript_file_without_a_tree_is_not_completed_but_still_moves_by_brackets(
    cx: &mut TestAppContext,
) {
    let source = "class A { run() { if (ok) { call(x) } } }";
    let (temp, owner, mut v) = setup(cx, source.as_bytes());
    file_type(&temp, &owner, &mut v, "a.js");
    owner.update(&mut v, |s, cx| {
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
        s.request_syntax(id, vec![0..source.len()], cx);
    });
    v.run_until_parked();
    owner.read_with(&v, |s, _| {
        assert!(s.documents.active().unwrap().syntax.tree(0).is_none());
    });
    let call = source.find("call").unwrap();
    select(&owner, &mut v, &[(call, call)]);
    v.simulate_keystrokes("shift-cmd-enter");
    v.run_until_parked();
    assert_eq!(state(&owner, &v), (source.into(), Selection::caret(call)));
    owner.read_with(&v, |s, _| {
        assert!(!s.documents.active().unwrap().history.can_undo());
    });
    v.simulate_keystrokes("ctrl-shift-down");
    assert_eq!(state(&owner, &v).1, Selection::caret(call));
    v.simulate_keystrokes("ctrl-alt-[");
    assert_eq!(
        state(&owner, &v),
        (source.into(), Selection::caret(source.rfind('{').unwrap()))
    );
}

#[gpui::test]
fn toggle_comment_uses_hash_in_python(cx: &mut TestAppContext) {
    let original = "if ready:\n    return value\n";
    let (temp, owner, mut visual) = setup(cx, original.as_bytes());
    file_type(&temp, &owner, &mut visual, "sample.py");
    select(
        &owner,
        &mut visual,
        &[(
            original.find("return").unwrap(),
            original.find("return").unwrap(),
        )],
    );
    visual.simulate_keystrokes("cmd-/");
    assert_eq!(state(&owner, &visual).0, "if ready:\n    # return value\n");
    visual.simulate_keystrokes("cmd-/");
    assert_eq!(state(&owner, &visual).0, original);
}

#[gpui::test]
fn block_comment_falls_back_to_line_comments_in_python(cx: &mut TestAppContext) {
    let original = "x = 1\ny = 2\n";
    let (temp, owner, mut visual) = setup(cx, original.as_bytes());
    file_type(&temp, &owner, &mut visual, "sample.py");
    visual.simulate_keystrokes("cmd-a alt-shift-a");
    assert_eq!(state(&owner, &visual).0, "# x = 1\n# y = 2\n");
    visual.simulate_keystrokes("alt-shift-a");
    assert_eq!(state(&owner, &visual).0, original);
}

#[gpui::test]
fn both_comment_commands_use_hash_in_toml_and_yaml(cx: &mut TestAppContext) {
    for (path, source) in [
        ("sample.toml", "enabled = true\n"),
        ("sample.yaml", "enabled: true\n"),
    ] {
        let (temp, owner, mut visual) = setup(cx, source.as_bytes());
        file_type(&temp, &owner, &mut visual, path);
        visual.simulate_keystrokes("cmd-/");
        assert_eq!(state(&owner, &visual).0, format!("# {source}"));
        visual.simulate_keystrokes("alt-shift-a");
        assert_eq!(state(&owner, &visual).0, source);
    }
}

#[gpui::test]
fn markdown_line_comment_is_a_noop_and_block_comment_uses_html(cx: &mut TestAppContext) {
    let source = "  # Heading\n";
    let (temp, owner, mut visual) = setup(cx, source.as_bytes());
    file_type(&temp, &owner, &mut visual, "sample.md");
    visual.simulate_keystrokes("cmd-/");
    assert_eq!(state(&owner, &visual).0, source);
    select(&owner, &mut visual, &[(2, source.len() - 1)]);
    visual.simulate_keystrokes("alt-shift-a");
    assert_eq!(state(&owner, &visual).0, "  <!-- # Heading -->\n");
    visual.simulate_keystrokes("alt-shift-a");
    assert_eq!(state(&owner, &visual).0, source);
}

//! Postfix exercises the framed completion popup and the fake language server.
use super::Harness;
use gpui::TestAppContext;
use tempest_text::{Selection, SelectionSet};

fn setup(cx: &mut TestAppContext, source: &str, server_rows: &[&str]) -> Harness {
    let mut h = Harness::new(cx, source, true);
    h.owner.update(&mut h.v, |view, _| {
        view.settings.postfix_enabled = true;
    });
    h.answer(false, server_rows);
    h.caret(source.len());
    h
}

fn labels(list: &crate::state::completion::List) -> Vec<&str> {
    list.view
        .iter()
        .map(|row| list.payload[row.item as usize].label.as_str())
        .collect()
}

fn wait(h: &mut Harness, label: &str) {
    h.until(|view| {
        view.documents
            .active()
            .unwrap()
            .completion
            .showing
            .as_ref()
            .is_some_and(|list| labels(list).contains(&label))
    });
}

#[cfg(target_os = "macos")]
#[test]
fn the_longest_postfix_key_is_not_cut() {
    use crate::{
        completion::{ROW_LAYOUTS, ROW_RUNS},
        coverage_window_tests::native_text_context,
        theme_adapter::{ThemeAdapter, length},
    };

    let mut cx = native_text_context();
    let mut h = setup(&mut cx, "items.for", &["forEach"]);
    h.open();
    wait(&mut h, ".forin");
    ROW_LAYOUTS.with_borrow_mut(Vec::clear);
    ROW_RUNS.with_borrow_mut(Vec::clear);
    h.frame();

    let list = h.list().unwrap();
    let row = labels(&list)
        .iter()
        .position(|&label| label == ".forin")
        .unwrap();
    let bounds =
        h.v.debug_bounds(format!("completion-label-{row}").leak())
            .unwrap();
    let width = h.v.update(|window, app| {
        let style = &app.global::<ThemeAdapter>().scales.typography.code_sm;
        ROW_RUNS.with_borrow(|recorded| {
            let (_, runs, _) = recorded
                .iter()
                .rev()
                .find(|(index, _, _)| *index == row)
                .unwrap();
            window
                .text_system()
                .shape_line(".forin".into(), length(style.size), runs, None)
                .width
        })
    });
    ROW_LAYOUTS.with_borrow(|layouts| {
        let clipped: Vec<_> = layouts
            .iter()
            .map(|(_, layout)| layout.text())
            .filter(|text| text.ends_with('…'))
            .collect();
        assert!(clipped.is_empty(), "clipped labels: {clipped:?}");
    });
    assert!(
        bounds.size.width >= width,
        ".forin has {} for {width}",
        bounds.size.width
    );
    h.shutdown();
}

#[gpui::test]
fn rows_merge_and_share_the_servers_ranking(cx: &mut TestAppContext) {
    for (source, server, postfix, expected) in [
        ("items.for", "forEach", ".for", [".for", "forEach"]),
        ("item.log", "log", ".log", ["log", ".log"]),
    ] {
        let mut h = setup(cx, source, &[server]);
        h.open();
        wait(&mut h, postfix);
        let list = h.list().unwrap();
        let relevant: Vec<_> = labels(&list)
            .into_iter()
            .filter(|label| *label == server || *label == postfix)
            .collect();
        assert_eq!(relevant, expected);
        h.shutdown();
    }
}

#[gpui::test]
fn tab_wraps_the_statement_and_skips_server_resolve(cx: &mut TestAppContext) {
    let source = "  ready.if;";
    let mut h = setup(cx, source, &[]);
    h.caret(source.len() - 1);
    h.open();
    wait(&mut h, ".if");
    h.frame();
    h.v.simulate_keystrokes("tab");
    assert_eq!(h.text(), "  if (ready) {\n      \n  }");
    h.owner.read_with(&h.v, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(
            doc.selections,
            SelectionSet::caret("  if (ready) {\n      ".len())
        );
    });
    assert_eq!(h.resolves(), 0);
    h.shutdown();
}

#[gpui::test]
fn matching_carets_use_their_own_context_and_indent_in_one_undo(cx: &mut TestAppContext) {
    let source = "if (ok) {\n  ready.if\n}\nready.if\nuse(ready.if);\nready.ifElse;";
    let mut h = setup(cx, source, &[]);
    let carets: Vec<_> = source
        .match_indices("ready.if")
        .map(|(start, text)| Selection::caret(start + text.len()))
        .collect();
    h.owner.update(&mut h.v, |view, _| {
        view.documents
            .get_mut(view.documents.active.unwrap())
            .unwrap()
            .selections = SelectionSet {
            selections: carets.clone(),
        };
    });
    h.open();
    wait(&mut h, ".if");
    h.v.simulate_keystrokes("tab");
    assert_eq!(
        h.text(),
        "if (ok) {\n  if (ready) {\n      \n  }\n}\nif (ready) {\n    \n}\nuse(ready.if);\nready.ifElse;"
    );
    h.v.simulate_keystrokes("cmd-z");
    assert_eq!(h.text(), source);
    h.owner.read_with(&h.v, |view, _| {
        assert_eq!(
            view.documents.active().unwrap().selections.selections,
            carets
        );
    });
    h.shutdown();
}

#[gpui::test]
fn unpublished_tree_still_merges_postfix(cx: &mut TestAppContext) {
    let mut h = setup(cx, "items.for", &["forEach"]);
    let held = h.owner.update(&mut h.v, |view, _| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        doc.syntax = Default::default();
        doc.syntax
            .request(
                tempest_syntax::language_for_path("a.ts").unwrap(),
                doc.buffer.as_ref().unwrap().snapshot(),
                doc.version,
                Vec::new(),
            )
            .unwrap()
    });
    h.open();
    wait(&mut h, ".for");
    h.owner.read_with(&h.v, |view, _| {
        let doc = view.documents.active().unwrap();
        assert!(doc.syntax.tree(doc.version).is_none());
    });
    assert!(labels(&h.list().unwrap()).contains(&"forEach"));
    drop(held);
    h.shutdown();
}

#[gpui::test]
fn marked_filter_uses_committed_text_and_tab_first_commits(cx: &mut TestAppContext) {
    for auto_restore in [false, true] {
        let mut h = setup(cx, "items.", &[]);
        h.open();
        wait(&mut h, ".for");
        let before = h.list().unwrap();
        h.compose("fỏ");
        assert_eq!(h.text(), "items.");
        let marked = h.list().unwrap();
        assert_eq!(marked.query, before.query);
        assert_eq!(marked.view, before.view);
        h.v.update(|window, app| {
            h.owner.update(app, |view, cx| {
                assert!(!view.accept_completion(window, cx));
            })
        });
        if auto_restore {
            h.v.update(|window, app| {
                h.owner.update(app, |view, cx| {
                    gpui::EntityInputHandler::replace_text_in_range(view, None, "for", window, cx);
                })
            });
        } else {
            h.compose("for");
            h.v.simulate_keystrokes("tab");
        }
        assert_eq!(h.text(), "items.for");
        wait(&mut h, ".for");
        h.until(|view| {
            view.documents
                .active()
                .unwrap()
                .completion
                .showing
                .as_ref()
                .is_some_and(|list| list.query == "for" && labels(list).first() == Some(&".for"))
        });
        h.v.simulate_keystrokes("tab");
        assert_eq!(h.text(), "for (const item of items) {\n    \n}");
        h.shutdown();
    }
}

#[gpui::test]
fn power_save_pauses_the_automatic_popup_and_keeps_manual_postfix(cx: &mut TestAppContext) {
    let mut h = setup(cx, "value", &[]);
    h.v.dispatch_action(crate::actions::TogglePowerSave);
    h.v.simulate_input(".");
    h.v.simulate_input("if");
    h.advance(1000);
    h.no_request();
    h.open();
    wait(&mut h, ".if");
    h.shutdown();
}

#[gpui::test]
fn typing_after_the_dot_filters_the_merged_reply(cx: &mut TestAppContext) {
    let mut h = setup(cx, "items", &["forEach"]);
    h.mode("hold");
    h.v.simulate_input(".");
    h.wait_messages("textDocument/completion", 1);
    h.v.simulate_input("for");
    std::fs::write(h.fixture.log.with_extension("jsonl.release"), "").unwrap();
    wait(&mut h, ".for");
    let list = h.list().unwrap();
    assert_eq!(list.query, "for");
    assert_eq!(labels(&list).first(), Some(&".for"));
    assert_eq!(h.requests(), 1);
    h.shutdown();
}

#[gpui::test]
fn chooser_selects_the_outer_expression_at_each_matching_caret(cx: &mut TestAppContext) {
    let source = "a.b + c.d.not;\na.b + c.d.not;";
    let mut h = setup(cx, source, &[]);
    let carets: Vec<_> = source
        .match_indices(".not")
        .map(|(start, key)| Selection::caret(start + key.len()))
        .collect();
    h.owner.update(&mut h.v, |view, _| {
        view.documents
            .get_mut(view.documents.active.unwrap())
            .unwrap()
            .selections = SelectionSet {
            selections: carets.clone(),
        };
    });
    h.open();
    wait(&mut h, ".not");
    h.v.simulate_keystrokes("tab");
    h.until(|view| view.owned_popup() == Some(&crate::owned_popup::Owned::PostfixExpression));
    h.owner.read_with(&h.v, |view, _| {
        assert!(view.line_input.is_none());
        assert_eq!(
            view.popup
                .as_ref()
                .unwrap()
                .state
                .items
                .iter()
                .map(|item| item.text.as_str())
                .collect::<Vec<_>>(),
            ["c.d", "a.b + c.d"]
        );
        assert_eq!(
            view.postfix_expression_highlight(view.documents.active().unwrap()),
            Some(6..9)
        );
    });
    h.v.simulate_keystrokes("z down");
    h.owner.read_with(&h.v, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(view.postfix_expression_highlight(doc), Some(0..9));
    });
    assert_eq!(h.text(), source);
    h.v.simulate_keystrokes("enter");
    assert_eq!(h.text(), "!(a.b + c.d);\n!(a.b + c.d);");
    h.v.simulate_keystrokes("cmd-z");
    assert_eq!(h.text(), source);
    h.shutdown();
}

#[gpui::test]
fn disabling_a_template_on_its_settings_page_removes_its_completion_row(cx: &mut TestAppContext) {
    let mut h = setup(cx, "ready.if", &["ifValue"]);
    let config = tempfile::tempdir().unwrap();
    h.owner.update(&mut h.v, |view, _| {
        view.config_directory = Some(config.path().to_owned());
    });
    h.open();
    wait(&mut h, ".if");
    h.v.dispatch_action(crate::actions::PostfixTemplateSettings);
    h.frame();
    h.v.simulate_keystrokes("down space escape");
    h.open();
    h.until(|view| {
        let list = view
            .documents
            .active()
            .unwrap()
            .completion
            .showing
            .as_ref()
            .unwrap();
        !list.postfix_pending && labels(list) == ["ifValue"]
    });
    h.shutdown();
}

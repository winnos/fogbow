use crate::{
    foundation::Foundation,
    input::tests::{setup, setup_document, state},
    state::{
        diagnostics::{Diagnostic, Severity},
        documents::Document,
        folds::{FOLD_REVEAL_VISITS, Fold, Folds},
        snippet::SnippetSession,
    },
    theme_adapter::{ThemeAdapter, color},
};
use gpui::{Bounds, Entity, EntityInputHandler, TestAppContext, VisualTestContext};
use std::{ops::Range, sync::Arc};
use tempest_text::{Buffer, Selection, SelectionSet};

const SOURCE: &str = "function f() {\n  body();\n}\nbelow();\n";
const CONNECTED_FOLDS: &str =
    "import a from \"a\";\nimport b from \"b\"; function f() {\n  body();\n}\nbelow();\n";
const SPACED_OPENER: &str = "function f() {  \n  body();\n}\nbelow();\n";
const SHARED_HEADER: &str = "const o = { a: {\n  b: 1\n},\n  c: 2\n}";
const FOLD: &str = "alt-cmd-[";
const UNFOLD: &str = "alt-cmd-]";

fn select(owner: &Entity<Foundation>, visual: &mut VisualTestContext, selections: Vec<Selection>) {
    owner.update(visual, |view, cx| {
        view.documents
            .get_mut(view.documents.active.unwrap())
            .unwrap()
            .selections = SelectionSet { selections };
        cx.notify();
    });
}

fn draw(visual: &mut VisualTestContext) {
    visual.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });
}

fn inspect<T>(
    owner: &Entity<Foundation>,
    visual: &VisualTestContext,
    inspect: impl FnOnce(&Document) -> T,
) -> T {
    owner.read_with(visual, |view, _| inspect(view.documents.active().unwrap()))
}

fn rows(owner: &Entity<Foundation>, visual: &VisualTestContext) -> Vec<(usize, usize)> {
    inspect(owner, visual, |doc| {
        let buffer = doc.buffer.as_ref().unwrap();
        doc.folds
            .iter()
            .map(|fold| {
                (
                    buffer.byte_to_line(fold.start),
                    buffer.byte_to_line(fold.end),
                )
            })
            .collect()
    })
}

fn at(source: &str, word: &str) -> Selection {
    Selection::caret(source.find(word).unwrap())
}

#[gpui::test]
fn rust_folding_hides_the_function_body_with_fold_all(cx: &mut TestAppContext) {
    let source = "fn run() {\n    step();\n}\nfn step() {}\n";
    let (_temp, owner, mut visual) = setup_document(cx, "lib.rs", source.as_bytes());
    visual.simulate_keystrokes("alt-cmd-{");
    visual.run_until_parked();
    assert_eq!(rows(&owner, &visual), [(0, 2)]);
    assert_eq!(state(&owner, &visual).0, source);
}

#[gpui::test]
fn find_next_then_unfold_on_an_ordinary_row_preserves_other_folds(cx: &mut TestAppContext) {
    let text = "function a() {\n  first();\n}\nfunction b() {\n  second();\n}\nbetween();\nfunction c() {\n  third();\n}\nend();\n";
    let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
    visual.simulate_keystrokes("cmd-f alt-cmd-r cmd-a");
    visual.simulate_input(r"second\(\);\n\}\nbetween");
    visual.run_until_parked();
    draw(&mut visual);
    visual.update(|window, app| owner.update(app, |view, cx| view.focus_editor(window, cx)));
    visual.simulate_keystrokes("alt-cmd-{");
    visual.run_until_parked();
    draw(&mut visual);
    assert_eq!(rows(&owner, &visual), [(0, 2), (3, 5), (7, 9)]);
    select(&owner, &mut visual, vec![at(text, "first")]);
    draw(&mut visual);
    assert_eq!(rows(&owner, &visual), [(3, 5), (7, 9)]);
    visual.update(|window, app| {
        window.dispatch_keystroke(gpui::Keystroke::parse("cmd-g").unwrap(), app);
        owner.update(app, |view, cx| {
            let start = text.find("second").unwrap();
            let end = text.find("between").unwrap() + "between".len();
            let doc = view.documents.active().unwrap();
            assert_eq!(doc.find.current, Some(start..end));
            assert_eq!(doc.selections.selections[0].head, end);
            assert!(view.find.as_ref().unwrap().reveal_current.get());
            let intent = doc.folds.intent;
            let (_, bounds) = view.input.bounds.unwrap();
            view.input_range_bounds(start..end, bounds, window, cx)
                .unwrap();
            view.editor_command(crate::state::actions::ActionId::Unfold, window, cx);
            assert_eq!(view.documents.active().unwrap().folds.intent, intent + 1);
        });
    });
    draw(&mut visual);
    assert_eq!(rows(&owner, &visual), [(7, 9)]);
}

fn add_fold(buffer: &Buffer, folds: &mut Folds, header: usize, last: usize) {
    let row_end = |row| buffer.line_to_byte(row + 1) - usize::from(row + 1 < buffer.line_count());
    assert!(folds.insert(
        buffer,
        Fold {
            start: row_end(header),
            end: row_end(last),
            closer: None
        }
    ));
}

fn open_folded(
    cx: &mut TestAppContext,
) -> (tempfile::TempDir, Entity<Foundation>, VisualTestContext) {
    open_folded_text(cx, SOURCE)
}

fn open_folded_text(
    cx: &mut TestAppContext,
    source: &str,
) -> (tempfile::TempDir, Entity<Foundation>, VisualTestContext) {
    let (temp, owner, mut visual) = setup(cx, source.as_bytes());
    visual.simulate_keystrokes(FOLD);
    visual.run_until_parked();
    assert_eq!(rows(&owner, &visual), [(0, 2)]);
    (temp, owner, visual)
}

fn edit_fold_document(doc: &mut Document, range: Range<usize>, text: &str) {
    let tx = tempest_text::Transaction::new(
        vec![tempest_text::Change::new(range, text)],
        doc.selections.clone(),
        doc.selections.clone(),
    );
    doc.apply(&tx, tempest_text::EditKind::Isolated, Default::default())
        .unwrap();
}

fn edit_and_parse(
    owner: &Entity<Foundation>,
    visual: &mut VisualTestContext,
    range: Range<usize>,
    text: &str,
) {
    owner.update(visual, |view, cx| {
        let id = view.documents.active.unwrap();
        let doc = view.documents.get_mut(id).unwrap();
        edit_fold_document(doc, range, text);
        let windows = doc.syntax.desired();
        view.request_syntax(id, windows, cx);
    });
    visual.run_until_parked();
}

#[gpui::test]
fn an_inside_edit_that_keeps_the_block_keeps_the_fold(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = open_folded(cx);
    let at = SOURCE.find("body").unwrap();
    edit_and_parse(&owner, &mut visual, at..at + 4, "changed");
    assert_eq!(rows(&owner, &visual), [(0, 2)]);
    assert!(inspect(&owner, &visual, |doc| {
        let buffer = doc.buffer.as_ref().unwrap();
        let closer = doc.folds.iter().next().unwrap().closer.clone().unwrap();
        buffer.slice(closer).unwrap().to_string() == "}"
            && doc.syntax.tree(doc.version).is_some()
            && doc.folds.suspect_windows(buffer).is_empty()
    }));
}

#[gpui::test]
fn removing_the_opening_brace_drops_the_fold_after_the_parse(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = open_folded_text(cx, SPACED_OPENER);
    let opener = SPACED_OPENER.find('{').unwrap();
    edit_and_parse(&owner, &mut visual, opener..opener + 1, "");
    assert!(rows(&owner, &visual).is_empty());
}

#[gpui::test]
fn a_block_whose_end_moves_over_another_function_is_dropped_not_extended(cx: &mut TestAppContext) {
    let text = "function f() {\n  body();\n} // end f\nfunction g() {\n  other();\n}\n}\n";
    let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
    visual.simulate_keystrokes(FOLD);
    visual.run_until_parked();
    assert_eq!(rows(&owner, &visual), [(0, 1)]);
    let at = text.find("body();").unwrap();
    edit_and_parse(&owner, &mut visual, at..at + 7, "if (ok) {");
    assert!(rows(&owner, &visual).is_empty());
    assert!(inspect(&owner, &visual, |doc| {
        let buffer = doc.buffer.as_ref().unwrap();
        let candidate = tempest_syntax::structure::fold_at(
            doc.syntax.tree(doc.version).unwrap(),
            buffer,
            "typescript",
            0,
        )
        .unwrap();
        candidate.hidden_rows(buffer) == Some((0, 6))
    }));
}

#[gpui::test]
fn a_dropped_fold_never_adopts_an_unrelated_candidate(cx: &mut TestAppContext) {
    let text = "function f() { const x = {\n  body: 1\n};\n}\n";
    let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
    visual.simulate_keystrokes(FOLD);
    visual.run_until_parked();
    assert_eq!(rows(&owner, &visual), [(0, 3)]);
    let opener = text.find('{').unwrap();
    edit_and_parse(&owner, &mut visual, opener..opener + 1, ";");
    assert!(rows(&owner, &visual).is_empty());
    assert!(inspect(&owner, &visual, |doc| {
        let buffer = doc.buffer.as_ref().unwrap();
        let candidate = tempest_syntax::structure::fold_at(
            doc.syntax.tree(doc.version).unwrap(),
            buffer,
            "typescript",
            buffer.line_to_byte(1),
        )
        .unwrap();
        candidate.hidden_rows(buffer) == Some((0, 1))
    }));
}

#[gpui::test]
fn untouched_folds_are_not_revalidated(cx: &mut TestAppContext) {
    let text = "function f() {\n  body();\n}\nplain\nuntouched\nbelow\n";
    let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
    visual.simulate_keystrokes(FOLD);
    visual.run_until_parked();
    owner.update(&mut visual, |view, _| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        // A sentinel with no syntax candidate would disappear if it were queried.
        add_fold(doc.buffer.as_ref().unwrap(), &mut doc.folds, 3, 4);
    });
    let at = text.find("body").unwrap();
    edit_and_parse(&owner, &mut visual, at..at + 4, "work");
    assert_eq!(rows(&owner, &visual), [(0, 2), (3, 4)]);
}

fn change_fold_language(
    owner: &Entity<Foundation>,
    visual: &mut VisualTestContext,
    extension: &str,
) {
    owner.update(visual, |view, cx| {
        let id = view.documents.active.unwrap();
        let doc = view.documents.get_mut(id).unwrap();
        doc.path.set_extension(extension);
        let windows = doc.syntax.desired();
        view.request_syntax(id, windows, cx);
    });
    visual.run_until_parked();
}

#[gpui::test]
fn language_change_without_a_grammar_drops_every_fold(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = open_folded(cx);
    change_fold_language(&owner, &mut visual, "txt");
    assert!(rows(&owner, &visual).is_empty());
    assert!(inspect(&owner, &visual, |doc| doc
        .syntax
        .tree(doc.version)
        .is_none()));
}

#[gpui::test]
fn language_change_with_a_grammar_revalidates_every_fold(cx: &mut TestAppContext) {
    let text = "const x = [\n  1\n]\n/*\n  body\n*/\n";
    let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
    visual.simulate_keystrokes("alt-cmd-{");
    visual.run_until_parked();
    assert_eq!(rows(&owner, &visual), [(0, 2), (3, 5)]);
    change_fold_language(&owner, &mut visual, "json");
    assert_eq!(rows(&owner, &visual), [(0, 2)]);
}

#[gpui::test]
fn else_trailing_tokens_jsx_comment_import_and_eof_folds_validate(cx: &mut TestAppContext) {
    let text = "import a from 'a';\nimport b from 'b';\nif (ok) {\n  first();\n} else {\n  second();\n}\nconst x = [\n  1\n];\nconst y = <div>\n  hello\n</div>\n/* note\n * words\n*/";
    let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
    change_fold_language(&owner, &mut visual, "tsx");
    visual.simulate_keystrokes("alt-cmd-{");
    visual.run_until_parked();
    let expected = [(0, 1), (2, 3), (4, 6), (7, 8), (10, 12), (13, 15)];
    assert_eq!(rows(&owner, &visual), expected);
    for (before, after) in [
        ("b from", "c from"),
        ("first", "later"),
        ("second", "nextup"),
        ("  1", "  2"),
        ("hello", "world"),
        ("words", "lines"),
    ] {
        let at = text.find(before).unwrap();
        edit_and_parse(&owner, &mut visual, at..at + before.len(), after);
        assert_eq!(rows(&owner, &visual), expected, "{before}");
    }
}

#[gpui::test]
fn an_inner_fold_on_a_shared_header_survives_a_fresh_parse(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, SHARED_HEADER.as_bytes());
    select(
        &owner,
        &mut visual,
        vec![at(SHARED_HEADER, "a:"), at(SHARED_HEADER, "b:")],
    );
    visual.simulate_keystrokes(FOLD);
    visual.run_until_parked();
    assert_eq!(rows(&owner, &visual), [(0, 4), (0, 1)]);
    let at = SHARED_HEADER.find('1').unwrap();
    edit_and_parse(&owner, &mut visual, at..at + 1, "3");
    assert_eq!(rows(&owner, &visual), [(0, 4), (0, 1)]);
}

#[gpui::test]
fn a_background_tab_adopts_its_own_fold_validation(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = open_folded_text(cx, SPACED_OPENER);
    let other = temp.path().join("other.ts");
    std::fs::write(&other, SOURCE).unwrap();
    let first = inspect(&owner, &visual, |doc| doc.id);
    let opener = SPACED_OPENER.find('{').unwrap();
    owner.update(&mut visual, |view, cx| {
        let doc = view.documents.get_mut(first).unwrap();
        edit_fold_document(doc, opener..opener + 1, "");
        assert_eq!(doc.folds.len(), 1);
        let windows = doc.syntax.desired();
        view.request_syntax(first, windows, cx);
        view.open_document(other, cx);
        assert_ne!(view.documents.active, Some(first));
    });
    visual.run_until_parked();
    owner.read_with(&visual, |view, _| {
        assert_ne!(view.documents.active, Some(first));
        let doc = view.documents.get(first).unwrap();
        assert!(doc.syntax.tree(doc.version).is_some());
        assert!(doc.folds.is_empty());
    });
}

fn finish_draw(owner: &Entity<Foundation>, visual: &mut VisualTestContext, expected: Selection) {
    draw(visual);
    assert_eq!(state(owner, visual).1, expected);
    assert!(rows(owner, visual).is_empty(), "the reveal must be durable");
}

mod motion {
    use super::*;
    use crate::editor_commands::ADD_CARET_ROW_VISITS;

    #[gpui::test]
    fn down_from_a_folded_header_lands_on_the_next_visible_row(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = open_folded(cx);
        visual.simulate_keystrokes("down");
        draw(&mut visual);
        assert_eq!(state(&owner, &visual).1, at(SOURCE, "below"));
        assert_eq!(rows(&owner, &visual), [(0, 2)]);
    }

    #[gpui::test]
    fn up_onto_a_folded_block_lands_on_its_header(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = open_folded(cx);
        select(&owner, &mut visual, vec![at(SOURCE, "below")]);
        visual.simulate_keystrokes("up");
        draw(&mut visual);
        assert_eq!(state(&owner, &visual).1, Selection::caret(0));
        assert_eq!(rows(&owner, &visual), [(0, 2)]);
    }

    #[gpui::test]
    fn shift_down_selects_across_the_whole_fold(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = open_folded(cx);
        visual.simulate_keystrokes("shift-down");
        draw(&mut visual);
        assert_eq!(
            state(&owner, &visual).1,
            Selection {
                anchor: 0,
                head: SOURCE.find("below").unwrap()
            }
        );
        assert_eq!(rows(&owner, &visual), [(0, 2)]);
    }

    #[gpui::test]
    fn goal_column_survives_a_fold(cx: &mut TestAppContext) {
        let text = "function f() {\n  body();\n}\nx\nlong_target();\n";
        let (_temp, owner, mut visual) = open_folded_text(cx, text);
        select(&owner, &mut visual, vec![Selection::caret(8)]);
        visual.simulate_keystrokes("down");
        assert_eq!(state(&owner, &visual).1, at(text, "\nlong_target"));
        visual.simulate_keystrokes("down");
        assert_eq!(
            state(&owner, &visual).1,
            Selection::caret(text.find("long_target").unwrap() + 8)
        );
        draw(&mut visual);
        assert_eq!(rows(&owner, &visual), [(0, 2)]);
    }

    #[gpui::test]
    fn add_caret_below_skips_hidden_rows(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = open_folded(cx);
        visual.simulate_keystrokes("alt-cmd-down");
        draw(&mut visual);
        assert_eq!(
            inspect(&owner, &visual, |doc| doc.selections.selections.clone()),
            [at(SOURCE, "below"), Selection::caret(0),]
        );
        assert_eq!(rows(&owner, &visual), [(0, 2)]);
    }

    #[gpui::test]
    fn carets_to_line_ends_skip_hidden_rows_and_stop_at_the_cap(cx: &mut TestAppContext) {
        let hidden = 5_000;
        let text = format!(
            "function f() {{\n{}}}\n{}",
            "  body();\n".repeat(hidden - 1),
            "visible();\n".repeat(1_200)
        );
        let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
        visual.simulate_keystrokes(FOLD);
        visual.run_until_parked();
        assert_eq!(rows(&owner, &visual), [(0, hidden)]);
        select(
            &owner,
            &mut visual,
            vec![Selection {
                anchor: 0,
                head: text.len() - 1,
            }],
        );
        ADD_CARET_ROW_VISITS.set(0);
        visual.simulate_keystrokes("alt-shift-i");
        assert!(
            ADD_CARET_ROW_VISITS.get() <= SelectionSet::MAX + 2,
            "{} row visits",
            ADD_CARET_ROW_VISITS.get()
        );
        let caret_rows = inspect(&owner, &visual, |doc| {
            let buffer = doc.buffer.as_ref().unwrap();
            doc.selections
                .selections
                .iter()
                .map(|caret| buffer.byte_to_line(caret.head))
                .collect::<Vec<_>>()
        });
        assert_eq!(caret_rows.len(), SelectionSet::MAX);
        assert_eq!(caret_rows[0], hidden + SelectionSet::MAX - 1);
        assert_eq!(caret_rows[1], 0);
        assert!(!caret_rows.iter().any(|row| (1..=hidden).contains(row)));
        assert!(owner.read_with(&visual, |view, _| view.input.selection_cap.is_some()));
    }
}

mod line_units {
    use super::*;

    const BLOCK: &str = "function f() {\n  body();\n}\n";
    const SECOND: &str = "function g() {\n  if (ready) {\n    other();\n  }\n}\n";

    fn assert_lines(
        owner: &Entity<Foundation>,
        visual: &mut VisualTestContext,
        text: &str,
        folds: &[(usize, usize)],
    ) {
        visual.run_until_parked();
        draw(visual);
        assert_eq!(state(owner, visual).0, text);
        assert_eq!(rows(owner, visual), folds);
    }

    fn copy_text(visual: &mut VisualTestContext) -> String {
        visual.update(|_, cx| cx.read_from_clipboard().unwrap().text().unwrap())
    }

    #[gpui::test]
    fn move_line_down_over_a_folded_block_jumps_it_and_keeps_it_folded(cx: &mut TestAppContext) {
        let text = format!("above();\n{SOURCE}");
        let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
        select(&owner, &mut visual, vec![at(&text, "function")]);
        visual.simulate_keystrokes(FOLD);
        visual.run_until_parked();
        assert_eq!(rows(&owner, &visual), [(1, 3)]);
        select(&owner, &mut visual, vec![Selection::caret(0)]);
        visual.simulate_keystrokes("alt-down");
        assert_lines(
            &owner,
            &mut visual,
            &format!("{BLOCK}above();\nbelow();\n"),
            &[(0, 2)],
        );
        assert_eq!(state(&owner, &visual).1, Selection::caret(BLOCK.len()));
    }

    #[gpui::test]
    fn moving_a_folded_header_moves_the_block_and_keeps_it_folded(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = open_folded(cx);
        visual.simulate_keystrokes("alt-down");
        assert_lines(
            &owner,
            &mut visual,
            &format!("below();\n{BLOCK}"),
            &[(1, 3)],
        );
        visual.simulate_keystrokes("alt-up");
        assert_lines(&owner, &mut visual, SOURCE, &[(0, 2)]);
    }

    #[gpui::test]
    fn moving_a_block_with_nested_folds_keeps_every_fold(cx: &mut TestAppContext) {
        let text = format!("{SECOND}below();\n");
        let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
        visual.simulate_keystrokes("alt-cmd-{");
        visual.run_until_parked();
        assert_eq!(rows(&owner, &visual), [(0, 4), (1, 3)]);
        visual.simulate_keystrokes("alt-down");
        assert_lines(
            &owner,
            &mut visual,
            &format!("below();\n{SECOND}"),
            &[(1, 5), (2, 4)],
        );
    }

    #[gpui::test]
    fn moving_onto_the_last_row_without_a_newline_keeps_both_units(cx: &mut TestAppContext) {
        let text = SOURCE.trim_end_matches('\n');
        let (_temp, owner, mut visual) = open_folded_text(cx, text);
        visual.simulate_keystrokes("alt-down");
        let moved = format!("below();\n{}", BLOCK.trim_end_matches('\n'));
        assert_lines(&owner, &mut visual, &moved, &[(1, 3)]);
        let closer = inspect(&owner, &visual, |doc| {
            doc.folds.iter().next().unwrap().closer.clone()
        });
        assert_eq!(closer, Some(moved.len() - 1..moved.len()));
        visual.simulate_keystrokes("alt-up");
        assert_lines(&owner, &mut visual, text, &[(0, 2)]);
    }

    #[gpui::test]
    fn adjacent_folded_units_swap_in_one_command(cx: &mut TestAppContext) {
        let text = format!("{BLOCK}{SECOND}");
        let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
        visual.simulate_keystrokes("alt-cmd-{");
        visual.run_until_parked();
        assert_eq!(rows(&owner, &visual), [(0, 2), (3, 7), (4, 6)]);
        visual.simulate_keystrokes("alt-down");
        assert_lines(
            &owner,
            &mut visual,
            &format!("{SECOND}{BLOCK}"),
            &[(0, 4), (1, 3), (5, 7)],
        );
    }

    fn delete_from_hidden_anchor(cx: &mut TestAppContext, mixed: bool) {
        let text = format!("{SOURCE}tail();\n");
        let (_temp, owner, mut visual) = open_folded_text(cx, &text);
        let mut selections = vec![Selection {
            anchor: text.find("body").unwrap(),
            head: text.find("below").unwrap() + 2,
        }];
        if mixed {
            selections.insert(0, Selection::caret(0));
        }
        select(&owner, &mut visual, selections);
        visual.simulate_keystrokes("shift-cmd-k");
        assert_lines(&owner, &mut visual, "tail();\n", &[]);
        assert_eq!(inspect(&owner, &visual, |doc| doc.version), 1);
    }

    #[gpui::test]
    fn a_hidden_selection_endpoint_widens_to_its_whole_unit(cx: &mut TestAppContext) {
        delete_from_hidden_anchor(cx, false);
    }

    #[gpui::test]
    fn mixed_selections_coalesce_before_the_transaction(cx: &mut TestAppContext) {
        delete_from_hidden_anchor(cx, true);
    }

    #[gpui::test]
    fn duplicate_a_folded_line_copies_the_block_unfolded_below(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = open_folded(cx);
        visual.simulate_keystrokes("alt-shift-down");
        assert_lines(&owner, &mut visual, &format!("{BLOCK}{SOURCE}"), &[(0, 2)]);
        assert_eq!(state(&owner, &visual).1, Selection::caret(BLOCK.len()));
    }

    #[gpui::test]
    fn delete_a_folded_line_deletes_the_block(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = open_folded(cx);
        visual.simulate_keystrokes("shift-cmd-k");
        assert_lines(&owner, &mut visual, "below();\n", &[]);
    }

    #[gpui::test]
    fn delete_on_a_connected_fold_header_removes_the_entire_hidden_run(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, CONNECTED_FOLDS.as_bytes());
        visual.simulate_keystrokes("alt-cmd-{");
        visual.run_until_parked();
        draw(&mut visual);
        assert_eq!(rows(&owner, &visual), [(0, 1), (1, 3)]);
        assert!(inspect(&owner, &visual, |doc| {
            (1..=3).all(|row| doc.folds.map().is_hidden(row))
        }));
        visual.simulate_keystrokes("shift-cmd-k");
        assert_lines(&owner, &mut visual, "below();\n", &[]);
    }

    #[gpui::test]
    fn duplicate_on_adjacent_unfolded_rows_matches_the_unfolded_document(cx: &mut TestAppContext) {
        let text = format!("{SOURCE}x\ny\n");
        let duplicate = |owner, visual: &mut VisualTestContext| {
            select(owner, visual, vec![at(&text, "x\n"), at(&text, "y\n")]);
            visual.simulate_keystrokes("alt-shift-down");
            visual.run_until_parked();
            state(owner, visual).0
        };
        let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
        let unfolded = duplicate(&owner, &mut visual);
        assert_eq!(unfolded, format!("{SOURCE}x\nx\ny\ny\n"));

        let (_temp, owner, mut visual) = open_folded_text(cx, &text);
        assert_eq!(duplicate(&owner, &mut visual), unfolded);
    }

    #[gpui::test]
    fn duplicate_of_a_fold_at_eof_keeps_the_original_folded(cx: &mut TestAppContext) {
        let text = BLOCK.trim_end_matches('\n');
        let (_temp, owner, mut visual) = open_folded_text(cx, text);
        visual.simulate_keystrokes("alt-shift-down");
        assert_lines(&owner, &mut visual, &format!("{text}\n{text}"), &[(0, 2)]);
        assert_eq!(state(&owner, &visual).1, Selection::caret(text.len() + 1));
    }

    #[gpui::test]
    fn undo_of_a_folded_move_restores_text_unfolded(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = open_folded(cx);
        visual.simulate_keystrokes("alt-down");
        assert_lines(
            &owner,
            &mut visual,
            &format!("below();\n{BLOCK}"),
            &[(1, 3)],
        );
        visual.simulate_keystrokes("cmd-z");
        assert_lines(&owner, &mut visual, SOURCE, &[]);
    }

    #[gpui::test]
    fn copy_line_on_a_folded_header_copies_the_block(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = open_folded(cx);
        visual.simulate_keystrokes("cmd-c");
        assert_eq!(copy_text(&mut visual), BLOCK);
        assert_lines(&owner, &mut visual, SOURCE, &[(0, 2)]);
    }

    #[gpui::test]
    fn cut_line_on_a_folded_header_cuts_the_block(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = open_folded(cx);
        visual.simulate_keystrokes("cmd-x");
        assert_eq!(copy_text(&mut visual), BLOCK);
        assert_lines(&owner, &mut visual, "below();\n", &[]);
    }

    #[gpui::test]
    fn multi_caret_paste_of_a_copied_folded_block_distributes_by_physical_lines(
        cx: &mut TestAppContext,
    ) {
        let text = format!("{BLOCK}aaa();\nbbb();\nccc();\n");
        let (_temp, owner, mut visual) = open_folded_text(cx, &text);
        visual.simulate_keystrokes("cmd-c");
        select(
            &owner,
            &mut visual,
            ["aaa", "bbb", "ccc"]
                .map(|word| Selection::caret(text.find(word).unwrap() + 1))
                .to_vec(),
        );
        visual.simulate_keystrokes("cmd-v");
        assert_eq!(
            state(&owner, &visual).0,
            format!("{BLOCK}function f() {{\naaa();\nbody();\nbbb();\n}}\nccc();\n")
        );
    }

    #[gpui::test]
    fn toggle_comment_on_a_folded_header_comments_only_that_row(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = open_folded(cx);
        visual.simulate_keystrokes("cmd-/");
        visual.run_until_parked();
        assert_eq!(state(&owner, &visual).0, format!("// {SOURCE}"));
    }

    #[gpui::test]
    fn new_line_below_a_folded_header_unfolds_and_opens_under_the_header(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = open_folded(cx);
        visual.simulate_keystrokes("cmd-enter");
        let text = SOURCE.replacen('\n', "\n\n", 1);
        assert_lines(&owner, &mut visual, &text, &[]);
        assert_eq!(
            state(&owner, &visual).1,
            Selection::caret(SOURCE.find('\n').unwrap() + 1)
        );
    }

    #[gpui::test]
    fn new_line_above_a_folded_header_keeps_it_folded(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = open_folded(cx);
        visual.simulate_keystrokes("alt-cmd-enter");
        assert_lines(&owner, &mut visual, &format!("\n{SOURCE}"), &[(1, 3)]);
        assert_eq!(state(&owner, &visual).1, Selection::caret(0));
    }
}

mod folded_diagnostics {
    use super::*;
    use crate::state::{
        diagnostics::{Diagnostics, HIDDEN_SEVERITY_VISITS},
        problems::{Cache, Mark},
    };

    fn diagnostics(entries: impl IntoIterator<Item = (Range<usize>, Severity)>) -> Diagnostics {
        let mut entries: Vec<_> = entries
            .into_iter()
            .map(|(range, severity)| Diagnostic {
                server: tempest_lsp::lifecycle::ServerId(1),
                range,
                severity,
                unnecessary: false,
                deprecated: false,
                source: None,
                code: None,
                message: "Problem".into(),
            })
            .collect();
        entries.sort_by_key(|entry| entry.range.start);
        Diagnostics {
            entries: Arc::new(entries),
            revision: 1,
        }
    }

    fn publish(
        owner: &Entity<Foundation>,
        visual: &mut VisualTestContext,
        entries: impl IntoIterator<Item = (Range<usize>, Severity)>,
    ) {
        owner.update(visual, |view, cx| {
            let doc = view
                .documents
                .get_mut(view.documents.active.unwrap())
                .unwrap();
            let mut next = diagnostics(entries);
            next.revision += doc.diagnostics.revision;
            doc.diagnostics = next;
            cx.notify();
        });
    }

    fn painted_capsules(visual: &mut VisualTestContext, severity: Severity) -> usize {
        visual.update(|window, cx| {
            let colors = &cx.global::<ThemeAdapter>().theme.color;
            let tint = color(colors.fold_placeholder_tinted(severity.color(colors)));
            window
                .painted_quads()
                .iter()
                .filter(|quad| quad.background == tint.into())
                .count()
        })
    }

    fn painted_marks(visual: &mut VisualTestContext, severity: Severity) -> (usize, usize) {
        visual.update(|window, cx| {
            let a = cx.global::<ThemeAdapter>();
            let ink = color(severity.color(&a.theme.color));
            let scale = window.scale_factor();
            let dot = a.scales.metric.gutter_marker_dot * scale;
            let mark_width = a.scales.metric.scrollbar_mark_width * scale;
            let mark_height = a.scales.metric.scrollbar_mark_height * scale;
            let mut gutter = 0;
            let mut scrollbar = 0;
            for quad in window
                .painted_quads()
                .iter()
                .filter(|quad| quad.background == ink.into())
            {
                let width = quad.bounds.size.width.as_f32();
                let height = quad.bounds.size.height.as_f32();
                gutter += usize::from(width == dot && height == dot);
                scrollbar += usize::from(width == mark_width && height == mark_height);
            }
            (gutter, scrollbar)
        })
    }

    #[gpui::test]
    fn placeholder_takes_the_worst_hidden_severity(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = open_folded(cx);
        let body = SOURCE.find("body").unwrap();
        publish(
            &owner,
            &mut visual,
            [
                (0..8, Severity::Error),
                (body..body + 2, Severity::Info),
                (body + 2..body + 4, Severity::Warning),
            ],
        );
        for appearance in [
            crate::state::theme::Appearance::Dark,
            crate::state::theme::Appearance::Light,
        ] {
            visual.update(|_, cx| cx.set_global(ThemeAdapter::new(appearance)));
            draw(&mut visual);
            assert_eq!(painted_capsules(&mut visual, Severity::Warning), 1);
            assert_eq!(painted_capsules(&mut visual, Severity::Error), 0);
            assert_eq!(painted_capsules(&mut visual, Severity::Info), 0);
        }
    }

    #[gpui::test]
    fn connected_folds_tint_the_capsule_with_the_worst_hidden_severity(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, CONNECTED_FOLDS.as_bytes());
        visual.simulate_keystrokes("alt-cmd-{");
        visual.run_until_parked();
        assert_eq!(rows(&owner, &visual), [(0, 1), (1, 3)]);
        let import = CONNECTED_FOLDS.find("import b").unwrap();
        let body = CONNECTED_FOLDS.find("body").unwrap();
        publish(
            &owner,
            &mut visual,
            [
                (import..import + 6, Severity::Warning),
                (body..body + 4, Severity::Error),
            ],
        );
        draw(&mut visual);
        assert_eq!(painted_capsules(&mut visual, Severity::Error), 1);
        assert_eq!(painted_capsules(&mut visual, Severity::Warning), 0);
    }

    #[gpui::test]
    fn header_marker_aggregates_hidden_rows(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = open_folded(cx);
        let body = SOURCE.find("body").unwrap();
        publish(
            &owner,
            &mut visual,
            [(0..2, Severity::Info), (body..body + 4, Severity::Error)],
        );
        draw(&mut visual);
        assert_eq!(painted_marks(&mut visual, Severity::Error), (1, 1));
        assert_eq!(painted_marks(&mut visual, Severity::Info), (0, 0));
    }

    #[gpui::test]
    fn a_diagnostic_crossing_into_a_fold_tints_and_marks_once(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = open_folded(cx);
        let body = SOURCE.find("body").unwrap();
        publish(&owner, &mut visual, [(3..body + 4, Severity::Error)]);
        draw(&mut visual);
        assert_eq!(painted_capsules(&mut visual, Severity::Error), 1);
        assert_eq!(painted_marks(&mut visual, Severity::Error), (1, 1));
    }

    #[gpui::test]
    fn several_folded_headers_aggregate_without_a_full_list_query_each(cx: &mut TestAppContext) {
        let folds = 8;
        let text = format!("{}{}", "head\nbody\n".repeat(folds), "far\n".repeat(4_000));
        let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
        owner.update(&mut visual, |view, _| {
            let doc = view
                .documents
                .get_mut(view.documents.active.unwrap())
                .unwrap();
            let buffer = doc.buffer.as_ref().unwrap();
            let mut entries = Vec::new();
            for index in 0..folds {
                add_fold(buffer, &mut doc.folds, index * 2, index * 2 + 1);
                let at = buffer.line_to_byte(index * 2 + 1);
                entries.push((at..at + 4, Severity::Warning));
            }
            entries.extend((2 * folds..buffer.line_count() - 1).map(|row| {
                let at = buffer.line_to_byte(row);
                (at..at + 3, Severity::Info)
            }));
            doc.diagnostics = diagnostics(entries);
        });
        HIDDEN_SEVERITY_VISITS.set(0);
        draw(&mut visual);
        assert_eq!(painted_capsules(&mut visual, Severity::Warning), folds);
        assert!(
            HIDDEN_SEVERITY_VISITS.get() <= folds * 16,
            "{} visits",
            HIDDEN_SEVERITY_VISITS.get()
        );
    }

    #[test]
    fn scrollbar_marks_use_display_rows_and_rekey_on_fold() {
        let buffer = Buffer::new("header\nline\nline\ntarget\nheader\nline\nline\ntail\n");
        let target = buffer.line_to_byte(3);
        let diagnostics = diagnostics([(target..target + 6, Severity::Error)]);
        let mut cache = Cache::default();
        let mut folds = Folds::default();
        add_fold(&buffer, &mut folds, 0, 2);
        assert_eq!(
            cache.display_marks(
                1,
                &diagnostics,
                &buffer,
                folds.map(),
                (0, 0, folds.generation),
                70.,
                1.
            ),
            [Mark {
                y: 10.,
                severity: Severity::Error
            }],
        );
        assert!(folds.remove(0));
        add_fold(&buffer, &mut folds, 4, 6);
        assert_eq!(
            cache.display_marks(
                1,
                &diagnostics,
                &buffer,
                folds.map(),
                (0, 0, folds.generation),
                70.,
                1.
            ),
            [Mark {
                y: 30.,
                severity: Severity::Error
            }],
        );
        assert_eq!(cache.marks_computations, 2);
    }

    #[test]
    fn scrollbar_mark_steps_stay_bounded_by_pixel_height() {
        let hidden = 50_000;
        let buffer = Buffer::new(&"line\n".repeat(hidden + 1));
        let diagnostics = diagnostics([(
            buffer.line_to_byte(1)..buffer.line_to_byte(hidden + 1),
            Severity::Error,
        )]);
        let mut folds = Folds::default();
        add_fold(&buffer, &mut folds, 0, hidden);
        let mut cache = Cache::default();
        let marks = cache
            .display_marks(
                1,
                &diagnostics,
                &buffer,
                folds.map(),
                (0, 0, folds.generation),
                64.,
                3.,
            )
            .to_vec();
        assert!(cache.mark_steps <= 62, "{} steps", cache.mark_steps);
        assert_eq!(
            marks,
            [Mark {
                y: 0.,
                severity: Severity::Error
            }]
        );
    }

    #[gpui::test]
    fn marks_are_not_recomputed_while_scrolling_with_folds(cx: &mut TestAppContext) {
        let text = format!("{SOURCE}{}", "visible();\n".repeat(200));
        let (_temp, owner, mut visual) = open_folded_text(cx, &text);
        let body = text.find("body").unwrap();
        publish(&owner, &mut visual, [(body..body + 4, Severity::Error)]);
        draw(&mut visual);
        let count = |visual: &VisualTestContext| {
            owner.read_with(visual, |view, _| view.problems.borrow().marks_computations)
        };
        let before = count(&visual);
        assert_eq!(painted_marks(&mut visual, Severity::Error).1, 1);
        for _ in 0..5 {
            owner.update(&mut visual, |view, cx| view.scroll_editor(0., 96., cx));
            draw(&mut visual);
        }
        assert!(inspect(&owner, &visual, |doc| doc.viewport.borrow().y) > 0.);
        assert_eq!(rows(&owner, &visual), [(0, 2)]);
        assert_eq!(count(&visual), before);
    }

    #[gpui::test]
    fn diagnostic_jump_into_a_fold_unfolds_it(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = open_folded(cx);
        let body = SOURCE.find("body").unwrap();
        publish(&owner, &mut visual, [(body..body + 4, Severity::Warning)]);
        draw(&mut visual);
        assert_eq!(painted_capsules(&mut visual, Severity::Warning), 1);
        visual.simulate_keystrokes("f8");
        finish_draw(&owner, &mut visual, Selection::caret(body));
        assert_eq!(painted_capsules(&mut visual, Severity::Warning), 0);
        assert_eq!(painted_marks(&mut visual, Severity::Warning), (1, 1));
    }
}

mod lifecycle {
    use super::*;
    use crate::state::{
        completion::{Additional, ItemIdentity, ResolveState, ResolvedAnswer},
        documents::DocumentId,
    };

    fn settle(visual: &mut VisualTestContext) {
        visual.run_until_parked();
        draw(visual);
        visual.run_until_parked();
    }

    fn prepare_replace(
        owner: &Entity<Foundation>,
        visual: &mut VisualTestContext,
        query: &str,
        replacement: &str,
        regex: bool,
    ) {
        visual.simulate_keystrokes("alt-cmd-f");
        settle(visual);
        if regex {
            visual.simulate_keystrokes("alt-cmd-r");
        }
        visual.simulate_keystrokes("cmd-a");
        visual.simulate_input(query);
        settle(visual);
        visual.simulate_keystrokes("tab cmd-a");
        visual.simulate_input(replacement);
        settle(visual);
        visual.update(|window, app| owner.update(app, |view, cx| view.focus_editor(window, cx)));
    }

    fn replace_all(visual: &mut VisualTestContext) {
        let field = visual.debug_bounds("replace-field").unwrap();
        visual.simulate_click(field.center(), gpui::Modifiers::default());
        visual.simulate_keystrokes("alt-cmd-enter escape");
        settle(visual);
    }

    #[gpui::test]
    fn replace_all_inside_a_fold_keeps_it_folded(cx: &mut TestAppContext) {
        let text = SOURCE.replace("body();", "body(); body();");
        let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
        prepare_replace(&owner, &mut visual, "body", "work", false);
        select(&owner, &mut visual, vec![Selection::caret(0)]);
        visual.simulate_keystrokes(FOLD);
        settle(&mut visual);
        assert_eq!(rows(&owner, &visual), [(0, 2)]);
        replace_all(&mut visual);
        assert_eq!(state(&owner, &visual).0, text.replace("body", "work"));
        assert_eq!(rows(&owner, &visual), [(0, 2)]);
        assert_eq!(inspect(&owner, &visual, |doc| doc.version), 1);
    }

    #[gpui::test]
    fn equal_net_newline_replace_all_keeps_the_header_visible(cx: &mut TestAppContext) {
        let text = "// pre\nconst keep = 1;\nfunction f() {\n  body();\n  extra();\n}\nbelow();\n";
        let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
        prepare_replace(
            &owner,
            &mut visual,
            r"(// pre\n)|body\(\);\n[ ]+",
            "$1$1",
            true,
        );
        select(&owner, &mut visual, vec![at(text, "function")]);
        visual.simulate_keystrokes(FOLD);
        settle(&mut visual);
        assert_eq!(rows(&owner, &visual), [(2, 5)]);
        replace_all(&mut visual);
        let expected = "// pre\n// pre\nconst keep = 1;\nfunction f() {\n  extra();\n}\nbelow();\n";
        assert_eq!(state(&owner, &visual).0, expected);
        assert_eq!(rows(&owner, &visual), [(3, 5)]);
        assert_eq!(
            inspect(&owner, &visual, |doc| doc
                .folds
                .map()
                .runs(0..6)
                .collect::<Vec<_>>()),
            [0..4, 6..8]
        );
    }

    #[gpui::test]
    fn auto_import_into_folded_imports_keeps_them_folded(cx: &mut TestAppContext) {
        let text = "import a from 'a';\nimport b from 'b';\nimport c from 'c';\ntar;\n";
        let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
        visual.simulate_keystrokes(FOLD);
        settle(&mut visual);
        assert_eq!(rows(&owner, &visual), [(0, 2)]);
        let word = text.find("tar;").unwrap();
        let import = text.find("import b").unwrap();
        let additional = "import { target } from 'new-module';\n";
        select(&owner, &mut visual, vec![Selection::caret(word + 3)]);
        owner.update(&mut visual, |view, _| {
            overlays::completion(view, word);
            let doc = view
                .documents
                .get_mut(view.documents.active.unwrap())
                .unwrap();
            let list = doc.completion.showing.as_mut().unwrap();
            list.resolve.insert(
                0,
                ResolveState::Resolved(ResolvedAnswer {
                    version: doc.version,
                    identity: ItemIdentity {
                        list: list.id,
                        index: 0,
                    },
                    text: None,
                    detail: None,
                    documentation: None,
                    edit_text: None,
                    edit_range: None,
                    additional: Additional::Valid(vec![(import..import, additional.into())]),
                }),
            );
        });
        visual.simulate_keystrokes("tab");
        settle(&mut visual);
        assert_eq!(
            state(&owner, &visual).0,
            format!(
                "{}{additional}{}target;\n",
                &text[..import],
                &text[import..word]
            )
        );
        assert_eq!(rows(&owner, &visual), [(0, 3)]);
        assert_eq!(inspect(&owner, &visual, |doc| doc.version), 1);
    }

    #[gpui::test]
    fn typing_at_a_folded_header_end_unfolds(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = open_folded(cx);
        visual.simulate_keystrokes("cmd-right");
        visual.simulate_input("x");
        assert_eq!(state(&owner, &visual).0, SOURCE.replacen('\n', "x\n", 1));
        assert!(rows(&owner, &visual).is_empty());
    }

    #[gpui::test]
    fn enter_at_a_folded_header_end_unfolds(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = open_folded(cx);
        visual.simulate_keystrokes("cmd-right enter");
        let (text, caret) = state(&owner, &visual);
        let header_end = SOURCE.find('\n').unwrap();
        assert_eq!(&text[..=header_end], &SOURCE[..=header_end]);
        assert_eq!(text.lines().count(), SOURCE.lines().count() + 1);
        assert!(caret.head > header_end);
        assert!(rows(&owner, &visual).is_empty());
    }

    #[gpui::test]
    fn deleting_the_closing_brace_unfolds(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = open_folded(cx);
        let closer = SOURCE.find('}').unwrap();
        visual.update(|window, app| {
            owner.update(app, |view, cx| {
                view.replace_text_in_range(Some(closer..closer + 1), "", window, cx);
                assert!(view.documents.active().unwrap().folds.is_empty());
            })
        });
        assert_eq!(state(&owner, &visual).0, SOURCE.replacen('}', "", 1));
    }

    #[gpui::test]
    fn undo_and_redo_of_an_inside_edit_keep_the_fold(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
        prepare_replace(&owner, &mut visual, "body", "work", false);
        select(&owner, &mut visual, vec![Selection::caret(0)]);
        visual.simulate_keystrokes(FOLD);
        settle(&mut visual);
        replace_all(&mut visual);
        assert_eq!(rows(&owner, &visual), [(0, 2)]);
        assert_eq!(state(&owner, &visual).0, SOURCE.replace("body", "work"));
        for (key, text) in [
            ("cmd-z", SOURCE.into()),
            ("shift-cmd-z", SOURCE.replace("body", "work")),
        ] {
            visual.simulate_keystrokes(key);
            settle(&mut visual);
            assert_eq!(state(&owner, &visual).0, text);
            assert_eq!(rows(&owner, &visual), [(0, 2)]);
        }
    }

    #[gpui::test]
    fn tab_and_shift_tab_through_hidden_snippet_stops_reveal_them(cx: &mut TestAppContext) {
        let text = "function f() {\n  first();\n}\nfunction g() {\n  second();\n}\nvisible();\n";
        let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
        visual.simulate_keystrokes("alt-cmd-{");
        settle(&mut visual);
        assert_eq!(rows(&owner, &visual), [(0, 2), (3, 5)]);
        let span = |word: &str| {
            let start = text.find(word).unwrap();
            start..start + word.len()
        };
        let first = span("first");
        let visible = span("visible");
        let second = span("second");
        owner.update(&mut visual, |view, _| {
            let doc = view
                .documents
                .get_mut(view.documents.active.unwrap())
                .unwrap();
            let before = SelectionSet {
                selections: vec![Selection {
                    anchor: first.start,
                    head: first.end,
                }],
            };
            let mut snippet = SnippetSession::start(
                vec![
                    vec![first.clone()],
                    vec![visible.clone()],
                    vec![second.clone()],
                    vec![text.len()..text.len()],
                ],
                &before,
            )
            .unwrap();
            doc.selections = snippet.step(false);
            doc.snippet = Some(snippet);
        });
        assert_eq!(state(&owner, &visual).1.range(), visible);
        visual.simulate_keystrokes("tab");
        settle(&mut visual);
        assert_eq!(state(&owner, &visual).1.range(), second);
        assert_eq!(rows(&owner, &visual), [(0, 2)]);
        visual.simulate_keystrokes("shift-tab shift-tab");
        settle(&mut visual);
        assert_eq!(state(&owner, &visual).1.range(), first);
        assert!(rows(&owner, &visual).is_empty());
    }

    fn switch(owner: &Entity<Foundation>, visual: &mut VisualTestContext, id: DocumentId) {
        visual.update(|window, app| {
            owner.update(app, |view, cx| view.switch_document(id, window, cx))
        });
        settle(visual);
    }

    #[gpui::test]
    fn folds_survive_a_tab_switch(cx: &mut TestAppContext) {
        let (temp, owner, mut visual) = open_folded(cx);
        let first = inspect(&owner, &visual, |doc| doc.id);
        let path = temp.path().join("other.ts");
        std::fs::write(&path, SOURCE).unwrap();
        owner.update(&mut visual, |view, cx| view.open_document(path, cx));
        settle(&mut visual);
        assert_ne!(inspect(&owner, &visual, |doc| doc.id), first);
        assert!(rows(&owner, &visual).is_empty());
        switch(&owner, &mut visual, first);
        assert_eq!(rows(&owner, &visual), [(0, 2)]);
        assert!(placeholder(&mut visual).is_some());
    }

    #[gpui::test]
    fn folds_survive_an_in_place_path_change(cx: &mut TestAppContext) {
        let (temp, owner, mut visual) = open_folded(cx);
        let before = inspect(&owner, &visual, |doc| {
            (
                doc.id,
                doc.folds.iter().cloned().collect::<Vec<_>>(),
                doc.folds.map().clone(),
            )
        });
        let renamed = temp.path().join("renamed.ts");
        std::fs::rename(temp.path().join("a.ts"), &renamed).unwrap();
        owner.update(&mut visual, |view, cx| {
            let disk = tempest_project::open_file(&renamed).unwrap().disk;
            view.documents.retarget(before.0, disk).unwrap();
            cx.notify();
        });
        settle(&mut visual);
        assert_eq!(
            inspect(&owner, &visual, |doc| {
                (
                    doc.id,
                    doc.folds.iter().cloned().collect::<Vec<_>>(),
                    doc.folds.map().clone(),
                )
            }),
            before
        );
        assert!(placeholder(&mut visual).is_some());
    }

    #[gpui::test]
    fn closing_and_reopening_starts_without_folds(cx: &mut TestAppContext) {
        let (temp, owner, mut visual) = open_folded(cx);
        let id = inspect(&owner, &visual, |doc| doc.id);
        owner.update(&mut visual, |view, cx| view.close_document(id, cx));
        settle(&mut visual);
        assert!(owner.read_with(&visual, |view, _| view.documents.get(id).is_none()));
        owner.update(&mut visual, |view, cx| {
            view.open_document(temp.path().join("a.ts"), cx)
        });
        settle(&mut visual);
        assert_ne!(inspect(&owner, &visual, |doc| doc.id), id);
        assert_eq!(state(&owner, &visual).0, SOURCE);
        assert!(rows(&owner, &visual).is_empty());
    }

    #[gpui::test]
    fn reload_from_disk_drops_folds(cx: &mut TestAppContext) {
        let (temp, owner, mut visual) = open_folded(cx);
        let path = temp.path().join("a.ts");
        let disk = SOURCE.replace("body", "disk");
        visual.simulate_keystrokes("cmd-down");
        visual.simulate_input("local");
        assert_eq!(rows(&owner, &visual), [(0, 2)]);
        std::fs::write(&path, &disk).unwrap();
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(42))
            .unwrap();
        visual.simulate_keystrokes("cmd-s");
        settle(&mut visual);
        assert!(owner.read_with(&visual, |view, _| view.save_conflict_visible()));
        visual.simulate_keystrokes("tab space");
        settle(&mut visual);
        assert_eq!(state(&owner, &visual).0, disk);
        assert!(rows(&owner, &visual).is_empty());
        assert!(!inspect(&owner, &visual, |doc| doc.dirty));
    }

    #[gpui::test]
    fn large_file_fold_actions_do_nothing(cx: &mut TestAppContext) {
        let threshold = crate::state::file_policy::FILE_THRESHOLDS.large_file_bytes as usize;
        let line = "// padding\n";
        let text = format!("{SOURCE}{}", line.repeat(threshold / line.len() + 1));
        let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
        visual.simulate_keystrokes("alt-cmd-[ alt-cmd-{ alt-cmd-] alt-cmd-}");
        settle(&mut visual);
        assert!(inspect(&owner, &visual, |doc| {
            let size = doc.buffer.as_ref().unwrap().len_bytes();
            size > threshold
                && !doc.mode.language_features_enabled()
                && doc.syntax.tree(doc.version).is_none()
                && doc.syntax.desired().is_empty()
                && doc.folds.is_empty()
                && doc.version == 0
        }));
        assert!(placeholder(&mut visual).is_none());
    }

    #[gpui::test]
    fn multi_caret_telex_with_a_caret_below_a_fold(cx: &mut TestAppContext) {
        let text = "const above = '';\nfunction f() {\n  body();\n}\nconst below = '';\n";
        let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
        select(&owner, &mut visual, vec![at(text, "function")]);
        visual.simulate_keystrokes(FOLD);
        settle(&mut visual);
        assert_eq!(rows(&owner, &visual), [(1, 3)]);
        let carets = text
            .match_indices("''")
            .map(|(at, _)| Selection::caret(at + 1))
            .collect();
        select(&owner, &mut visual, carets);
        visual.simulate_input("x");
        assert_eq!(state(&owner, &visual).0, text.replace("''", "'x'"));
        visual.simulate_keystrokes("cmd-z");
        assert_eq!(state(&owner, &visual).0, text);
        assert_eq!(rows(&owner, &visual), [(1, 3)]);
        for marked in ["tie", "tiế"] {
            mark(&owner, &mut visual, marked);
            draw(&mut visual);
            assert_eq!(state(&owner, &visual).0, text);
            assert_eq!(
                owner.read_with(&visual, |view, _| {
                    view.editor_snapshot().unwrap().0.serialize()
                }),
                text.replacen("''", &format!("'{marked}'"), 1)
            );
            assert!(placeholder(&mut visual).is_some());
        }
        visual.simulate_input("tiếng");
        settle(&mut visual);
        assert_eq!(state(&owner, &visual).0, text.replace("''", "'tiếng'"));
        assert_eq!(rows(&owner, &visual), [(1, 3)]);
        assert!(owner.read_with(&visual, |view, _| view.composition().is_none()));
        assert_eq!(
            inspect(&owner, &visual, |doc| doc.selections.selections.len()),
            2
        );
    }
}

#[gpui::test]
fn alt_cmd_bracket_folds_the_function_at_the_caret(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
    let head = at(SOURCE, "body");
    select(&owner, &mut visual, vec![head]);
    visual.simulate_keystrokes(FOLD);
    visual.run_until_parked();
    assert_eq!(rows(&owner, &visual), [(0, 2)]);
    assert_eq!(
        state(&owner, &visual),
        (SOURCE.into(), Selection::caret(SOURCE.find('\n').unwrap()))
    );
}

#[gpui::test]
fn alt_cmd_close_bracket_unfolds_it(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = open_folded(cx);
    let before = state(&owner, &visual);
    visual.simulate_keystrokes(UNFOLD);
    assert!(rows(&owner, &visual).is_empty());
    assert_eq!(state(&owner, &visual), before);
}

#[gpui::test]
fn unfolding_a_shared_header_opens_only_the_outer_fold(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, SHARED_HEADER.as_bytes());
    select(&owner, &mut visual, vec![at(SHARED_HEADER, "b:")]);
    visual.simulate_keystrokes(FOLD);
    visual.run_until_parked();
    draw(&mut visual);
    assert_eq!(rows(&owner, &visual), [(0, 1)], "folded the inner block");

    visual.simulate_keystrokes(FOLD);
    visual.run_until_parked();
    draw(&mut visual);
    visual.simulate_keystrokes(UNFOLD);
    draw(&mut visual);
    assert_eq!(
        rows(&owner, &visual),
        [(0, 1)],
        "the inner block stays folded"
    );
    assert!(inspect(&owner, &visual, |doc| doc.folds.map().is_hidden(1)));
    assert!(!inspect(&owner, &visual, |doc| doc
        .folds
        .map()
        .is_hidden(3)));
}

#[gpui::test]
fn folding_both_blocks_on_a_shared_header_is_independent_of_caret_order(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, SHARED_HEADER.as_bytes());
    let outer = at(SHARED_HEADER, "a:");
    let inner = at(SHARED_HEADER, "b:");
    for carets in [[outer, inner], [inner, outer]] {
        select(&owner, &mut visual, carets.to_vec());
        visual.simulate_keystrokes(FOLD);
        visual.run_until_parked();
        draw(&mut visual);
        assert_eq!(
            rows(&owner, &visual),
            [(0, 4), (0, 1)],
            "both candidates fold for {carets:?}"
        );
        assert!(inspect(&owner, &visual, |doc| doc.folds.map().is_hidden(4)));
        visual.simulate_keystrokes("alt-cmd-}");
    }
}

fn hold_syntax(
    owner: &Entity<Foundation>,
    visual: &mut VisualTestContext,
) -> crate::state::syntax::SyntaxJob {
    owner.update(visual, |view, _| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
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
fn fold_runs_through_the_pending_command_dispatcher(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
    select(&owner, &mut visual, vec![at(SOURCE, "body")]);
    let held = hold_syntax(&owner, &mut visual);
    visual.simulate_keystrokes(FOLD);
    assert_eq!(
        inspect(&owner, &visual, |doc| doc
            .syntax
            .pending_command
            .map(|command| command.id)),
        Some(crate::state::syntax::SyntaxCommand::Fold),
    );
    let result = std::thread::spawn(move || held.run()).join().unwrap();
    owner.update(&mut visual, |view, _| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        doc.syntax.finish(result, doc.version);
    });
    visual.simulate_keystrokes("left");
    assert_eq!(rows(&owner, &visual), [(0, 2)]);
    assert_eq!(
        state(&owner, &visual).1.head,
        SOURCE.find('\n').unwrap() - 1
    );
    assert!(inspect(&owner, &visual, |doc| doc
        .syntax
        .pending_command
        .is_none()));
}

#[gpui::test]
fn fold_on_a_header_row_uses_that_rows_candidate(cx: &mut TestAppContext) {
    let text = "const o = { a: {\n  b: 1\n},\n  c: 2\n}";
    let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
    select(&owner, &mut visual, vec![at(text, "a:")]);
    visual.simulate_keystrokes(FOLD);
    visual.run_until_parked();
    assert_eq!(rows(&owner, &visual), [(0, 4)]);
}

#[gpui::test]
fn fold_from_a_later_import_folds_the_group(cx: &mut TestAppContext) {
    let text = "import a from 'a';\nimport b from 'b';\nimport c from 'c';\nconst x = a;\n";
    let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
    select(&owner, &mut visual, vec![at(text, "b from")]);
    visual.simulate_keystrokes(FOLD);
    visual.run_until_parked();
    assert_eq!(rows(&owner, &visual), [(0, 2)]);
    assert_eq!(state(&owner, &visual).1.head, text.find('\n').unwrap());
}

#[gpui::test]
fn fold_inside_a_body_folds_the_innermost_block(cx: &mut TestAppContext) {
    let text = "function f() {\n  if (ok) {\n    body();\n  }\n}\n";
    let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
    select(&owner, &mut visual, vec![at(text, "body")]);
    visual.simulate_keystrokes(FOLD);
    visual.run_until_parked();
    assert_eq!(rows(&owner, &visual), [(1, 3)]);
}

#[gpui::test]
fn fold_waits_for_a_fresh_tree_then_runs(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
    let held = hold_syntax(&owner, &mut visual);
    visual.simulate_input(" ");
    visual.simulate_keystrokes(FOLD);
    assert!(rows(&owner, &visual).is_empty());
    assert!(inspect(&owner, &visual, |doc| doc
        .syntax
        .pending_command
        .is_some()));
    let result = std::thread::spawn(move || held.run()).join().unwrap();
    owner.update(&mut visual, |view, cx| {
        let id = view.documents.active.unwrap();
        let doc = view.documents.get_mut(id).unwrap();
        doc.syntax.finish(result, doc.version);
        let ranges = doc.syntax.desired();
        view.request_syntax(id, ranges, cx);
    });
    visual.run_until_parked();
    assert_eq!(rows(&owner, &visual), [(0, 2)]);
    assert!(inspect(&owner, &visual, |doc| doc
        .syntax
        .pending_command
        .is_none()));
}

#[gpui::test]
fn fold_without_a_tree_does_nothing(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
    owner.update(&mut visual, |view, _| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        doc.path.set_extension("txt");
        doc.syntax = Default::default();
    });
    visual.simulate_keystrokes(FOLD);
    visual.run_until_parked();
    assert!(rows(&owner, &visual).is_empty());
    assert_eq!(state(&owner, &visual), (SOURCE.into(), Selection::caret(0)));
    assert!(inspect(&owner, &visual, |doc| doc
        .syntax
        .pending_command
        .is_none()));
}

#[gpui::test]
fn fold_moves_hidden_carets_to_the_outer_header_end(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
    select(
        &owner,
        &mut visual,
        vec![at(SOURCE, "body"), at(SOURCE, "below"), at(SOURCE, "}")],
    );
    visual.simulate_keystrokes(FOLD);
    visual.run_until_parked();
    assert_eq!(rows(&owner, &visual), [(0, 2)]);
    assert_eq!(
        inspect(&owner, &visual, |doc| doc.selections.selections.clone()),
        [
            Selection::caret(SOURCE.find('\n').unwrap()),
            at(SOURCE, "below")
        ],
    );
}

#[test]
fn fold_merging_a_relocated_caret_keeps_every_head_visible() {
    let buffer = Buffer::new("0123456789\nabcdefghijkl\n0123456789\nend");
    let mut folds = Folds::default();
    add_fold(&buffer, &mut folds, 0, 2);
    let mut selections = SelectionSet {
        selections: vec![
            Selection::caret(30),
            Selection {
                head: 5,
                anchor: 20,
            },
        ],
    };
    assert!(folds.relocate_heads(&buffer, &mut selections));
    assert_eq!(
        selections.selections,
        [Selection {
            head: 5,
            anchor: 20
        }]
    );
}

#[gpui::test]
fn fold_keeps_the_primary_identity(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
    let primary = Selection {
        anchor: SOURCE.len() - 1,
        head: SOURCE.find("below").unwrap(),
    };
    select(&owner, &mut visual, vec![primary, at(SOURCE, "body")]);
    visual.simulate_keystrokes(FOLD);
    visual.run_until_parked();
    assert_eq!(rows(&owner, &visual), [(0, 2)]);
    assert_eq!(state(&owner, &visual).1, primary);
}

#[test]
fn nested_fold_relocates_to_the_outer_visible_header() {
    let buffer = Buffer::new("outer\ninner\nbody\n}\n}\nend");
    let mut folds = Folds::default();
    add_fold(&buffer, &mut folds, 0, 4);
    add_fold(&buffer, &mut folds, 1, 3);
    let mut selections = SelectionSet::caret(buffer.line_to_byte(2));
    assert!(folds.relocate_heads(&buffer, &mut selections));
    assert_eq!(selections, SelectionSet::caret("outer".len()));
}

#[gpui::test]
fn fold_with_an_active_mirrored_snippet_stop_ends_it_like_a_click(cx: &mut TestAppContext) {
    let text = "function f() {\n  body();\n  body();\n}\n";
    let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
    owner.update(&mut visual, |view, _| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        let stops = text
            .match_indices("body")
            .map(|(start, word)| start..start + word.len())
            .collect::<Vec<_>>();
        doc.selections.selections = stops
            .iter()
            .map(|stop| Selection {
                anchor: stop.start,
                head: stop.end,
            })
            .collect();
        doc.snippet = SnippetSession::start(vec![stops, vec![]], &doc.selections);
        assert!(doc.snippet.is_some());
    });
    visual.simulate_keystrokes(FOLD);
    visual.run_until_parked();
    assert_eq!(rows(&owner, &visual), [(0, 3)]);
    assert!(inspect(&owner, &visual, |doc| doc.snippet.is_none()));
}

#[gpui::test]
fn several_carets_fold_and_unfold_each_block(cx: &mut TestAppContext) {
    let text = "function f() {\n  a();\n}\nfunction g() {\n  b();\n}\n";
    let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
    select(
        &owner,
        &mut visual,
        vec![at(text, "b();"), at(text, "a();")],
    );
    visual.simulate_keystrokes(FOLD);
    visual.run_until_parked();
    assert_eq!(rows(&owner, &visual), [(0, 2), (3, 5)]);
    let before = inspect(&owner, &visual, |doc| doc.selections.clone());
    visual.simulate_keystrokes(UNFOLD);
    assert!(rows(&owner, &visual).is_empty());
    assert_eq!(
        inspect(&owner, &visual, |doc| doc.selections.clone()),
        before
    );
}

fn placeholder(visual: &mut VisualTestContext) -> Option<Bounds<gpui::ScaledPixels>> {
    visual.update(|window, cx| {
        let ink = color(
            cx.global::<ThemeAdapter>()
                .theme
                .color
                .editor_fold_placeholder,
        );
        window
            .painted_quads()
            .iter()
            .find(|quad| quad.background == ink.into())
            .map(|quad| quad.bounds)
    })
}

struct PaintedPlaceholderText {
    capsule: Bounds<gpui::Pixels>,
    ellipsis: Range<gpui::Pixels>,
    closer: Range<gpui::Pixels>,
}

thread_local! {
    static PAINTED_PLACEHOLDER_TEXT: std::cell::Cell<Option<PaintedPlaceholderText>> = const { std::cell::Cell::new(None) };
}

pub(crate) fn observe_placeholder_text(
    capsule: Bounds<gpui::Pixels>,
    ellipsis: Range<gpui::Pixels>,
    closer: Range<gpui::Pixels>,
) {
    PAINTED_PLACEHOLDER_TEXT.set(Some(PaintedPlaceholderText {
        capsule,
        ellipsis,
        closer,
    }));
}

#[gpui::test]
fn painted_closer_has_the_zoomed_gap_and_equal_capsule_padding(cx: &mut TestAppContext) {
    let (_temp, _owner, mut visual) = open_folded(cx);
    for zoom_step in [None, Some(2)] {
        let (zoom, minimum_gap) = visual.update(|_, app| {
            crate::theme_adapter::zoom_editor(zoom_step, app);
            let a = app.global::<ThemeAdapter>();
            let zoom = crate::editor::fold_zoom(a);
            (zoom, a.scales.metric.fold_placeholder_closer_gap * zoom)
        });
        if zoom_step.is_some() {
            assert!(zoom > 1.);
        }
        PAINTED_PLACEHOLDER_TEXT.take();
        draw(&mut visual);
        let painted = PAINTED_PLACEHOLDER_TEXT
            .take()
            .expect("painted closer text");
        assert!(placeholder(&mut visual).is_some());
        let gap = f32::from(painted.closer.start - painted.ellipsis.end);
        let left = f32::from(painted.ellipsis.start - painted.capsule.origin.x);
        let right = f32::from(painted.capsule.right() - painted.closer.end);
        assert!(
            gap + 0.001 >= minimum_gap,
            "painted gap {gap} is smaller than the zoomed token {minimum_gap}"
        );
        assert!(
            (left - right).abs() < 0.001,
            "painted inner paddings differ: {left} and {right}"
        );
    }
}

#[gpui::test]
fn placeholder_shows_the_closer_token_when_the_end_row_is_hidden(cx: &mut TestAppContext) {
    let text = "const x = <div>\n  content\n  end</div>\n";
    let (temp, owner, mut visual) = setup(cx, text.as_bytes());
    owner.update(&mut visual, |view, _| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        doc.path = temp.path().join("a.tsx");
        doc.syntax = Default::default();
    });
    draw(&mut visual);
    visual.run_until_parked();
    visual.simulate_keystrokes(FOLD);
    visual.run_until_parked();
    draw(&mut visual);
    visual.update(|window, app| {
        let ink = color(
            app.global::<ThemeAdapter>()
                .theme
                .color
                .editor_fold_placeholder,
        );
        let capsule = window
            .painted_quads()
            .into_iter()
            .find(|quad| quad.background == ink.into())
            .expect("painted capsule");
        let half_size = capsule
            .bounds
            .size
            .width
            .as_f32()
            .min(capsule.bounds.size.height.as_f32())
            / 2.;
        let corners = capsule.corner_radii;
        for corner in [
            corners.top_left,
            corners.top_right,
            corners.bottom_left,
            corners.bottom_right,
        ] {
            assert!(
                (corner.as_f32() - half_size).abs() <= 1.,
                "corner radius {corner:?} must fit the capsule's smaller dimension"
            );
        }
    });
    let start = text.find("</div>").unwrap();
    assert_eq!(
        inspect(&owner, &visual, |doc| doc
            .folds
            .header(0)
            .unwrap()
            .closer
            .clone()),
        Some(start..start + "</div>".len())
    );
}

#[gpui::test]
fn else_row_stays_visible_after_folding_the_if_block(cx: &mut TestAppContext) {
    let text = "if (flag) {\n  yes();\n} else {\n  no();\n}\n";
    let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
    visual.simulate_keystrokes(FOLD);
    visual.run_until_parked();
    assert_eq!(rows(&owner, &visual), [(0, 1)]);
    assert_eq!(
        inspect(&owner, &visual, |doc| doc.folds.map().to_buffer(1)),
        2
    );
}

#[gpui::test]
fn find_next_into_a_fold_unfolds_it(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = open_folded(cx);
    visual.simulate_keystrokes("cmd-f cmd-a");
    visual.simulate_input("body");
    visual.simulate_keystrokes("enter");
    let start = SOURCE.find("body").unwrap();
    finish_draw(
        &owner,
        &mut visual,
        Selection {
            anchor: start,
            head: start + 4,
        },
    );
}

fn find_body_and_focus_editor(owner: &Entity<Foundation>, visual: &mut VisualTestContext) {
    visual.simulate_keystrokes("cmd-f cmd-a");
    visual.simulate_input("body");
    visual.run_until_parked();
    draw(visual);
    visual.update(|window, app| owner.update(app, |view, cx| view.focus_editor(window, cx)));
    let start = SOURCE.find("body").unwrap();
    assert!(owner.read_with(visual, |view, _| view.find_open()));
    assert_eq!(
        inspect(owner, visual, |doc| doc.find.current.clone()),
        Some(start..start + 4)
    );
}

fn assert_fold_survives_closing_find(owner: &Entity<Foundation>, visual: &mut VisualTestContext) {
    visual.run_until_parked();
    draw(visual);
    assert_eq!(rows(owner, visual), [(0, 2)], "fold with find open");
    visual.simulate_keystrokes("escape");
    draw(visual);
    assert!(!owner.read_with(visual, |view, _| view.find_open()));
    assert_eq!(rows(owner, visual), [(0, 2)], "fold after Escape");
}

#[gpui::test]
fn fold_keeps_the_block_closed_with_an_open_find_match(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
    find_body_and_focus_editor(&owner, &mut visual);
    visual.simulate_keystrokes(FOLD);
    assert_fold_survives_closing_find(&owner, &mut visual);
}

#[gpui::test]
fn fold_all_keeps_the_block_closed_with_an_open_find_match(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
    find_body_and_focus_editor(&owner, &mut visual);
    visual.simulate_keystrokes("alt-cmd-{");
    assert_fold_survives_closing_find(&owner, &mut visual);
}

#[gpui::test]
fn find_next_reveals_the_hidden_start_of_a_match_with_a_visible_head(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
    visual.simulate_keystrokes("cmd-f alt-cmd-r cmd-a");
    visual.simulate_input(r"body\(\);\n\}\nbelow");
    visual.run_until_parked();
    draw(&mut visual);
    visual.update(|window, app| owner.update(app, |view, cx| view.focus_editor(window, cx)));
    visual.simulate_keystrokes(FOLD);
    visual.run_until_parked();
    draw(&mut visual);
    assert_eq!(rows(&owner, &visual), [(0, 2)]);

    visual.simulate_keystrokes("cmd-g");
    let start = SOURCE.find("body").unwrap();
    let end = SOURCE.find("below").unwrap() + "below".len();
    finish_draw(
        &owner,
        &mut visual,
        Selection {
            anchor: start,
            head: end,
        },
    );
}

#[gpui::test]
fn multiline_match_from_a_header_into_a_fold_unfolds_it(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = open_folded(cx);
    visual.simulate_keystrokes("cmd-f");
    owner.update(&mut visual, |view, cx| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        doc.find.current = Some(0..SOURCE.find("body").unwrap() + 4);
        view.find.as_ref().unwrap().reveal_current.set(true);
        cx.notify();
    });
    finish_draw(&owner, &mut visual, Selection::caret(0));
}

#[gpui::test]
fn go_to_line_inside_a_fold_unfolds_it(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = open_folded(cx);
    visual.simulate_keystrokes("ctrl-g");
    visual.simulate_input("2");
    visual.simulate_keystrokes("enter");
    finish_draw(
        &owner,
        &mut visual,
        Selection::caret(SOURCE.find('\n').unwrap() + 1),
    );
}

fn set_diagnostic(doc: &mut Document, range: Range<usize>) {
    doc.diagnostics.entries = Arc::new(vec![Diagnostic {
        server: tempest_lsp::lifecycle::ServerId(1),
        range,
        severity: Severity::Error,
        unnecessary: false,
        deprecated: false,
        source: None,
        code: None,
        message: "Problem".into(),
    }]);
    doc.diagnostics.revision += 1;
}

#[gpui::test]
fn next_problem_inside_a_fold_unfolds_it(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = open_folded(cx);
    let start = SOURCE.find("body").unwrap();
    owner.update(&mut visual, |view, cx| {
        set_diagnostic(
            view.documents
                .get_mut(view.documents.active.unwrap())
                .unwrap(),
            start..start + 4,
        );
        cx.notify();
    });
    visual.simulate_keystrokes("f8");
    finish_draw(&owner, &mut visual, Selection::caret(start));
}

#[gpui::test]
fn back_navigation_into_a_fold_unfolds_it(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
    let start = SOURCE.find("body").unwrap();
    select(&owner, &mut visual, vec![Selection::caret(start)]);
    visual.simulate_keystrokes("ctrl-g");
    visual.simulate_input("1");
    visual.simulate_keystrokes("enter");
    visual.simulate_keystrokes(FOLD);
    visual.run_until_parked();
    assert_eq!(rows(&owner, &visual), [(0, 2)]);
    visual.simulate_keystrokes("cmd-[");
    finish_draw(&owner, &mut visual, Selection::caret(start));
}

#[gpui::test]
fn undo_restoring_a_caret_inside_a_fold_unfolds_it(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
    let head = at(SOURCE, "body");
    select(&owner, &mut visual, vec![head]);
    visual.simulate_input("x");
    select(&owner, &mut visual, vec![Selection::caret(0)]);
    visual.simulate_keystrokes(FOLD);
    visual.run_until_parked();
    assert_eq!(rows(&owner, &visual), [(0, 2)]);
    visual.simulate_keystrokes("cmd-z");
    finish_draw(&owner, &mut visual, head);
    assert_eq!(state(&owner, &visual).0, SOURCE);
}

#[gpui::test]
fn reveal_visits_are_bounded_and_zero_while_scrolling(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, "head\nbody\n".repeat(256).as_bytes());
    owner.update(&mut visual, |view, cx| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        for i in 0..256 {
            add_fold(
                doc.buffer.as_ref().unwrap(),
                &mut doc.folds,
                i * 2,
                i * 2 + 1,
            );
        }
        cx.notify();
    });
    draw(&mut visual);
    FOLD_REVEAL_VISITS.set(0);
    select(&owner, &mut visual, vec![Selection::caret(10)]);
    draw(&mut visual);
    let visits = FOLD_REVEAL_VISITS.get();
    assert!(visits > 0 && visits <= 11, "{visits} reveal probes");
    FOLD_REVEAL_VISITS.set(0);
    for _ in 0..100 {
        owner.update(&mut visual, |view, cx| {
            view.scroll_editor_by_axis(3., false, cx)
        });
        draw(&mut visual);
    }
    assert_eq!(FOLD_REVEAL_VISITS.get(), 0);
}

#[gpui::test]
fn go_to_line_reveals_one_of_ten_thousand_folds_with_indexed_work(cx: &mut TestAppContext) {
    use crate::state::folds::{DISPLAY_MAP_BUILDS, FOLD_REVEAL_WORK};

    let count = 10_000;
    let source = "function f() {\n  body();\n}\n".repeat(count);
    let (_temp, owner, mut visual) = setup(cx, source.as_bytes());
    visual.simulate_keystrokes("alt-cmd-{");
    visual.run_until_parked();
    draw(&mut visual);
    let body = (count / 2) * 3 + 1;
    inspect(&owner, &visual, |doc| {
        assert_eq!(doc.folds.len(), count);
        assert!(doc.folds.map().is_hidden(body));
    });

    visual.simulate_keystrokes("ctrl-g");
    visual.simulate_input(&(body + 1).to_string());
    FOLD_REVEAL_VISITS.set(0);
    FOLD_REVEAL_WORK.set(Default::default());
    DISPLAY_MAP_BUILDS.set(0);
    visual.simulate_keystrokes("enter");
    draw(&mut visual);

    let visits = FOLD_REVEAL_VISITS.get();
    let work = FOLD_REVEAL_WORK.get();
    let builds = DISPLAY_MAP_BUILDS.get();
    println!(
        "one reveal among {count} folds: {visits} lookup visits, {work:?}, {builds} full map builds"
    );
    inspect(&owner, &visual, |doc| {
        let buffer = doc.buffer.as_ref().unwrap();
        assert_eq!(
            doc.selections,
            SelectionSet::caret(buffer.line_to_byte(body))
        );
        assert_eq!(doc.folds.len(), count - 1);
        assert!(doc.folds.header(body - 1).is_none());
        assert!(!doc.folds.map().is_hidden(body));
        assert!(doc.folds.map().is_hidden(body - 3));
        assert!(doc.folds.map().is_hidden(body + 3));
        let display = doc.folds.map().to_display(body);
        assert_eq!(doc.folds.map().to_buffer(display), body);
    });
    assert_eq!(
        (work.cloned, work.reindexed, work.rebuilt, builds),
        (0, 0, 0, 0),
        "a local reveal must not copy or rebuild the fold set"
    );
    let height = count.next_power_of_two().trailing_zeros() as usize + 1;
    assert!(
        visits > 0 && visits <= 2 * height + 4,
        "{visits} lookup visits"
    );
    assert!(
        work.updated > 0 && work.updated <= 12 * height,
        "{} update visits",
        work.updated
    );
}

#[gpui::test]
fn folding_works_in_a_read_only_file(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
    owner.update(&mut visual, |view, cx| {
        view.documents
            .get_mut(view.documents.active.unwrap())
            .unwrap()
            .read_only_reason = Some("Read only".into());
        cx.notify();
    });
    visual.simulate_keystrokes(FOLD);
    visual.run_until_parked();
    assert_eq!(rows(&owner, &visual), [(0, 2)]);
    inspect(&owner, &visual, |doc| {
        assert_eq!(doc.buffer.as_ref().unwrap().serialize(), SOURCE);
        assert_eq!(doc.version, 0);
        assert!(!doc.dirty && !doc.history.can_undo());
    });
}

fn mark(owner: &Entity<Foundation>, visual: &mut VisualTestContext, marked: &str) {
    visual.update(|window, cx| {
        owner.update(cx, |view, cx| {
            view.replace_and_mark_text_in_range(None, marked, None, window, cx);
        })
    });
}

fn mark_at_header(
    owner: &Entity<Foundation>,
    visual: &mut VisualTestContext,
    secondary: bool,
) -> usize {
    let head = SOURCE.find('\n').unwrap();
    let mut selections = vec![Selection::caret(head)];
    if secondary {
        selections.push(at(SOURCE, "below"));
    }
    select(owner, visual, selections);
    visual.simulate_input("x");
    assert_eq!(
        state(owner, visual).0.matches('x').count(),
        if secondary { 2 } else { 1 }
    );
    visual.simulate_keystrokes("cmd-z");
    assert_eq!(state(owner, visual).0, SOURCE);
    visual.simulate_keystrokes(FOLD);
    visual.run_until_parked();
    assert_eq!(rows(owner, visual), [(0, 2)]);
    draw(visual);
    head
}

#[gpui::test]
fn fold_action_during_composition_commits_first(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
    select(&owner, &mut visual, vec![at(SOURCE, "body")]);
    visual.simulate_input("x");
    visual.simulate_keystrokes("cmd-z");
    assert_eq!(state(&owner, &visual).0, SOURCE);
    mark(&owner, &mut visual, "tiế");
    assert_eq!(state(&owner, &visual).0, SOURCE);
    visual.simulate_keystrokes(FOLD);
    visual.run_until_parked();
    assert!(owner.read_with(&visual, |view, _| view.composition().is_none()));
    assert!(state(&owner, &visual).0.contains("tiếbody"));
    assert_eq!(rows(&owner, &visual), [(0, 2)]);
}

#[gpui::test]
fn telex_at_a_folded_header_end_keeps_the_placeholder_until_commit(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
    let head = mark_at_header(&owner, &mut visual, false);
    let before = placeholder(&mut visual).unwrap();
    for text in ["tie", "tiế"] {
        mark(&owner, &mut visual, text);
        draw(&mut visual);
        assert!(placeholder(&mut visual).unwrap().origin.x > before.origin.x);
        assert_eq!(state(&owner, &visual).0, SOURCE);
    }
    visual.simulate_input("tiếng");
    draw(&mut visual);
    assert!(placeholder(&mut visual).is_none());
    assert!(rows(&owner, &visual).is_empty());
    assert_eq!(
        state(&owner, &visual).0,
        format!("{}tiếng{}", &SOURCE[..head], &SOURCE[head..])
    );
}

#[gpui::test]
fn cancelling_a_composition_at_a_folded_header_keeps_the_fold(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
    mark_at_header(&owner, &mut visual, false);
    mark(&owner, &mut visual, "tiế");
    draw(&mut visual);
    assert!(placeholder(&mut visual).is_some());
    visual.simulate_keystrokes("cmd-z");
    draw(&mut visual);
    assert_eq!(state(&owner, &visual).0, SOURCE);
    assert_eq!(rows(&owner, &visual), [(0, 2)]);
    assert!(placeholder(&mut visual).is_some());
}

#[gpui::test]
fn composition_moves_a_lens_without_a_collapsed_fold(cx: &mut TestAppContext) {
    let source = "prefix\nconst declaration = 1;\n";
    let (_temp, owner, mut visual) = setup(cx, source.as_bytes());
    select(&owner, &mut visual, vec![Selection::caret(0)]);
    owner.update(&mut visual, |view, _| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        assert!(doc.folds.is_empty());
        assert!(doc.folds.set_lens_lines(vec![1]));
    });
    for (marked, line) in [("tiế\n", 2), ("tiếng\n\n", 3)] {
        mark(&owner, &mut visual, marked);
        owner.read_with(&visual, |view, _| {
            let doc = view.documents.active().unwrap();
            assert!(doc.folds.is_empty());
            assert_eq!(doc.folds.map().lens_at(1), Some(1));
            let (buffer, selections, preview) = view.editor_snapshot().unwrap();
            assert!(preview.is_some());
            let map = view.display_map_of(
                view.documents.groups.focused(),
                doc,
                &buffer,
                &selections,
                preview.as_ref(),
            );
            assert_eq!(map.lens_at(line), Some(line));
            assert_eq!(map.to_display(line), line + 1);
            assert_eq!(
                buffer.line(line).unwrap().to_string(),
                "const declaration = 1;\n"
            );
        });
    }
}

#[gpui::test]
fn telex_at_a_header_end_with_a_secondary_caret_below_the_fold(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
    let head = mark_at_header(&owner, &mut visual, true);
    mark(&owner, &mut visual, "tiế");
    draw(&mut visual);
    assert!(placeholder(&mut visual).is_some());
    assert_eq!(
        owner.read_with(&visual, |view, _| view
            .editor_snapshot()
            .unwrap()
            .0
            .serialize()
            .matches("tiế")
            .count()),
        1
    );
    assert_eq!(state(&owner, &visual).0, SOURCE);
    visual.simulate_input("tiếng");
    let below = SOURCE.find("below").unwrap();
    assert_eq!(
        state(&owner, &visual).0,
        format!(
            "{}tiếng{}tiếng{}",
            &SOURCE[..head],
            &SOURCE[head..below],
            &SOURCE[below..]
        ),
    );
    assert!(rows(&owner, &visual).is_empty());
}

mod overlays {
    use super::*;
    use crate::state::{
        actions::ActionId,
        completion::{
            Additional, CompletionAnswer, ItemPayload, ItemRanges, List, MainEdit, Requesting,
        },
        hover::WordKey,
        lsp::ItemAnswer,
        signature::{Showing, label_layout},
    };
    use gpui::{Modifiers, Pixels, point};
    use tempest_lsp::{
        capabilities::{ServerCapabilities, SignatureOptions},
        lifecycle::{Connection, Encoding},
        rpc::Router,
        signature::{Help, Signature},
    };

    fn attach_overlays(
        owner: &Entity<Foundation>,
        visual: &mut VisualTestContext,
    ) -> tokio::runtime::Runtime {
        let runtime = crate::state::lsp::tests::runtime();
        let router = {
            let _entered = runtime.enter();
            Router::start(tokio::io::empty(), tokio::io::sink(), None).0
        };
        visual.update(|window, app| {
            window.activate_window();
            owner.update(app, |view, cx| {
                view.lsp_status.connection = Some(Connection {
                    router,
                    encoding: Encoding::Utf8,
                    capabilities: Arc::new(ServerCapabilities {
                        signature_help: Some(SignatureOptions::default()),
                        hover: true,
                        ..Default::default()
                    }),
                    generation: 1,
                    process_id: std::process::id(),
                });
                cx.notify();
            })
        });
        visual.run_until_parked();
        draw(visual);
        runtime
    }

    pub(super) fn completion(view: &mut Foundation, start: usize) {
        let current = view.signature_current().unwrap();
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        let head = doc.selections.selections[0].head;
        let request = Requesting {
            ticket: doc.completion.slots.completion.begin(&current),
            word_start: start,
            request_caret: head,
            origin_caret: head,
            displaced: false,
            manual: true,
        };
        let mut list = List::prepare(
            1,
            &request,
            CompletionAnswer {
                version: doc.version,
                incomplete: false,
                truncated: false,
                items: vec![ItemAnswer {
                    payload: ItemPayload {
                        label: "target".into(),
                        label_detail: None,
                        label_description: None,
                        kind: 6,
                        detail: None,
                        documentation: None,
                        deprecated: false,
                        preselect: false,
                        sort_text: None,
                        filter_text: "target".into(),
                        insert: "target".into(),
                        snippet: false,
                        edit_text: None,
                        raw: Arc::new(serde_json::Value::Null),
                    },
                    ranges: ItemRanges {
                        version: doc.version,
                        main: MainEdit::Default { invalid: false },
                        additional: Additional::Valid(Vec::new()),
                    },
                }],
            },
        );
        list.apply_ranked(list.rank(|| false).unwrap());
        doc.completion.showing = Some(list);
    }

    fn signature(view: &mut Foundation) {
        let current = view.signature_current().unwrap();
        let ticket = view.signature.slot.begin(&current);
        let help = Arc::new(Help {
            signatures: vec![Signature {
                label: "target(value: string)".into(),
                documentation: None,
                parameters: vec![],
                active_parameter: None,
            }],
            active_signature: 0,
            active_parameter: None,
            raw: serde_json::Value::Null,
        });
        view.signature.seen = Some(current);
        view.signature.showing = Some(Showing {
            ticket,
            label: label_layout(&help),
            help,
            parameter: Default::default(),
            documentation: Default::default(),
        });
    }

    fn paint_caret(visual: &mut VisualTestContext) -> Bounds<Pixels> {
        visual.update(|window, cx| {
            let a = cx.global::<ThemeAdapter>();
            let ink = color(a.theme.color.editor_caret);
            let scale = window.scale_factor();
            let q = window
                .painted_quads()
                .into_iter()
                .find(|quad| {
                    quad.background == ink.into()
                        && quad.bounds.size.width == (a.scales.border.indicator * scale).into()
                        && quad.bounds.size.height
                            == (a.scales.typography.code_md.line * scale).into()
                })
                .expect("painted primary caret");
            Bounds::new(
                point(
                    (q.bounds.origin.x.as_f32() / scale).into(),
                    (q.bounds.origin.y.as_f32() / scale).into(),
                ),
                gpui::size(
                    (q.bounds.size.width.as_f32() / scale).into(),
                    (q.bounds.size.height.as_f32() / scale).into(),
                ),
            )
        })
    }

    #[gpui::test]
    fn shrinking_after_an_anchor_query_keeps_the_jumped_to_caret_visible(cx: &mut TestAppContext) {
        use crate::theme_adapter::length;

        let text = format!("{SOURCE}{}", "// line\n".repeat(180));
        let (_tmp, owner, mut visual) = setup(cx, text.as_bytes());
        visual.simulate_keystrokes(FOLD);
        visual.run_until_parked();
        assert_eq!(rows(&owner, &visual), [(0, 2)]);
        visual.simulate_resize(gpui::size(length(800.), length(800.)));
        draw(&mut visual);
        let row = 100;
        let head = inspect(&owner, &visual, |doc| {
            doc.buffer.as_ref().unwrap().line_to_byte(row)
        });
        let (old_y, old_height, display) = visual.update(|window, app| {
            assert!(owner.read(app).caret_anchor_rect(0, window, app).is_some());
            owner.update(app, |view, cx| view.select_at(head, false, false, cx));
            assert!(
                owner
                    .read(app)
                    .caret_anchor_rect(head, window, app)
                    .is_some()
            );
            let before = {
                let doc = owner.read(app).documents.active().unwrap();
                let viewport = doc.viewport.borrow();
                assert!(
                    !viewport.reveal_caret,
                    "the anchor query already settled the jump"
                );
                (viewport.y, viewport.height, doc.folds.map().to_display(row))
            };
            window.resize(gpui::size(length(800.), length(300.)));
            window.bounds_changed(app);
            window.draw(app).clear(app);
            before
        });
        assert!(old_y > 0.);

        let line =
            visual.update(|_, app| app.global::<ThemeAdapter>().scales.typography.code_md.line);
        let (y, height) = inspect(&owner, &visual, |doc| {
            let viewport = doc.viewport.borrow();
            (viewport.y, viewport.height)
        });
        let top = display as f32 * line;
        assert!(height < old_height && top + line > old_y + height);
        assert!(
            top >= y && top + line <= y + height + 0.01,
            "caret {top}..{} is clipped by the resized viewport {y}..{}",
            top + line,
            y + height
        );
        let caret = paint_caret(&mut visual);
        let area = owner.read_with(&visual, |view, _| view.input.bounds.unwrap().1);
        assert!(caret.origin.y >= area.origin.y && caret.bottom() <= area.bottom());
    }

    #[gpui::test]
    fn completion_popup_tracks_the_caret_in_the_frame_a_block_above_collapses(
        cx: &mut TestAppContext,
    ) {
        let text = format!(
            "function f() {{\n{}}}\n\n\n\ntarget\n{}",
            "  body();\n".repeat(100),
            "// tail\n".repeat(9)
        );
        let (_tmp, owner, mut visual) = setup(cx, text.as_bytes());
        let _connection = attach_overlays(&owner, &mut visual);
        let target = text.find("target").unwrap();
        owner.update(&mut visual, |view, cx| {
            view.select_at(target, false, false, cx);
        });
        draw(&mut visual);
        owner.update(&mut visual, |view, cx| {
            completion(view, target);
            cx.notify();
        });
        draw(&mut visual);
        assert!(visual.debug_bounds("completion-popup").is_some());
        let before_scroll = inspect(&owner, &visual, |doc| doc.viewport.borrow().y);
        assert!(before_scroll > 0.);
        visual.update(|window, app| {
            owner.update(app, |view, cx| {
                let doc = view
                    .documents
                    .get_mut(view.documents.active.unwrap())
                    .unwrap();
                doc.selections.selections.push(Selection::caret(0));
                view.editor_command(ActionId::Fold, window, cx);
            });
            window.refresh();
            window.draw(app).clear(app);
        });
        assert_eq!(rows(&owner, &visual), [(0, 101)]);
        let caret = paint_caret(&mut visual);
        let popup = visual
            .debug_bounds("completion-popup")
            .expect("first folded frame popup");
        let gap = f32::from(popup.origin.y - caret.bottom());
        let expected =
            visual.update(|_, app| app.global::<ThemeAdapter>().scales.metric.anchored_gap);
        assert!(
            (gap - expected).abs() <= 1.,
            "popup gap {gap}, expected {expected}"
        );
    }

    #[gpui::test]
    fn signature_panel_after_a_jump_into_a_fold_uses_the_revealed_scroll(cx: &mut TestAppContext) {
        let text = format!(
            "function f() {{\n{}  target();\n}}\n",
            "  body();\n".repeat(100)
        );
        let (_tmp, owner, mut visual) = setup(cx, text.as_bytes());
        let _connection = attach_overlays(&owner, &mut visual);
        visual.simulate_keystrokes(FOLD);
        visual.run_until_parked();
        assert_eq!(rows(&owner, &visual), [(0, 102)]);
        owner.update(&mut visual, |view, cx| {
            view.select_at(text.find("target").unwrap(), false, false, cx);
            signature(view);
        });
        draw(&mut visual);
        let panel = visual
            .debug_bounds("signature-help")
            .expect("first revealed frame signature");
        let caret = paint_caret(&mut visual);
        assert!(panel.bottom() <= caret.origin.y);
        assert!(inspect(&owner, &visual, |doc| doc.viewport.borrow().y) > 0.);
        assert!(rows(&owner, &visual).is_empty());
    }

    #[gpui::test]
    fn popup_with_a_hidden_anchor_is_suppressed(cx: &mut TestAppContext) {
        let (_tmp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
        let _connection = attach_overlays(&owner, &mut visual);
        let body = SOURCE.find("body").unwrap();
        mark(&owner, &mut visual, " ");
        owner.update(&mut visual, |view, cx| {
            completion(view, body);
            cx.notify();
        });
        draw(&mut visual);
        assert!(visual.debug_bounds("completion-popup").is_some());
        owner.update(&mut visual, |view, cx| {
            let doc = view
                .documents
                .get_mut(view.documents.active.unwrap())
                .unwrap();
            add_fold(doc.buffer.as_ref().unwrap(), &mut doc.folds, 0, 2);
            cx.notify();
        });
        draw(&mut visual);
        assert!(inspect(&owner, &visual, |doc| doc
            .completion
            .showing
            .is_some()));
        assert!(visual.debug_bounds("completion-popup").is_none());
    }

    #[gpui::test]
    fn lingering_hover_over_a_folded_word_is_dropped(cx: &mut TestAppContext) {
        let (_tmp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
        let _connection = attach_overlays(&owner, &mut visual);
        let start = SOURCE.find("body").unwrap();
        owner.update(&mut visual, |view, cx| {
            let doc = view.documents.active().unwrap();
            let key = WordKey {
                document: doc.id,
                version: doc.version,
                range: start..start + 4,
                selections: doc.selections.clone(),
            };
            assert!(
                view.diagnostic_hover
                    .point_at(None, Some(key.clone()), false, 0)
            );
            view.diagnostic_hover.tick(1, 0, 0);
            view.hover_documentation.requested = Some(key);
            cx.notify();
        });
        draw(&mut visual);
        assert!(owner.read_with(&visual, |view, _| view.diagnostic_hover.shown()));
        owner.update(&mut visual, |view, cx| {
            let doc = view
                .documents
                .get_mut(view.documents.active.unwrap())
                .unwrap();
            add_fold(doc.buffer.as_ref().unwrap(), &mut doc.folds, 0, 2);
            cx.notify();
        });
        draw(&mut visual);
        owner.read_with(&visual, |view, _| {
            assert!(view.diagnostic_hover.word().is_none());
            assert!(!view.diagnostic_hover.shown());
            assert!(view.hover_documentation.requested.is_none());
        });
    }

    #[gpui::test]
    fn hover_over_a_placeholder_requests_no_language_hover(cx: &mut TestAppContext) {
        let (_tmp, owner, mut visual) = setup(cx, b"headerWord\nbody\nnext\n");
        let _connection = attach_overlays(&owner, &mut visual);
        owner.update(&mut visual, |view, cx| {
            let doc = view
                .documents
                .get_mut(view.documents.active.unwrap())
                .unwrap();
            add_fold(doc.buffer.as_ref().unwrap(), &mut doc.folds, 0, 1);
            cx.notify();
        });
        draw(&mut visual);
        let capsule = placeholder(&mut visual).unwrap();
        let scale = visual.update(|window, _| window.scale_factor());
        let point = point(
            Pixels::from((capsule.origin.x.as_f32() + capsule.right().as_f32()) / (2. * scale)),
            Pixels::from((capsule.origin.y.as_f32() + capsule.bottom().as_f32()) / (2. * scale)),
        );
        visual.simulate_event(gpui::MouseMoveEvent {
            position: point,
            pressed_button: None,
            modifiers: Modifiers::default(),
        });
        draw(&mut visual);
        owner.read_with(&visual, |view, _| {
            assert!(view.diagnostic_hover.word().is_none());
            assert!(view.hover_request.is_none());
        });
    }

    fn marks_position(visual: &mut VisualTestContext) -> f32 {
        visual.update(|window, cx| {
            let a = cx.global::<ThemeAdapter>();
            let s = window.scale_factor();
            let ink = color(a.theme.color.diag_error);
            window
                .painted_quads()
                .iter()
                .find(|q| {
                    q.background == ink.into()
                        && q.bounds.size.width == (a.scales.metric.scrollbar_mark_width * s).into()
                        && q.bounds.size.height
                            == (a.scales.metric.scrollbar_mark_height * s).into()
                })
                .expect("painted scrollbar mark")
                .bounds
                .origin
                .y
                .as_f32()
                / s
        })
    }

    #[gpui::test]
    fn equal_sized_composition_projections_move_the_scrollbar_mark(cx: &mut TestAppContext) {
        let text = "headA\nbodyA\nproblem\nheadB\nbodyB\nlast\n";
        let (_tmp, owner, mut visual) = setup(cx, text.as_bytes());
        visual.simulate_keystrokes("cmd-f");
        visual.update(|window, app| {
            owner.update(app, |view, cx| {
                view.focus_editor(window, cx);
                assert!(view.find_open());
                let doc = view
                    .documents
                    .get_mut(view.documents.active.unwrap())
                    .unwrap();
                let buffer = doc.buffer.as_ref().unwrap();
                add_fold(buffer, &mut doc.folds, 0, 1);
                add_fold(buffer, &mut doc.folds, 3, 4);
                let start = text.find("problem").unwrap();
                set_diagnostic(doc, start..start + 1);
                cx.notify();
            });
        });
        mark(&owner, &mut visual, "x");
        assert!(owner.read_with(&visual, |view, _| view.composition().is_some()));

        let reveal = |word: &str, visual: &mut VisualTestContext| {
            owner.update(visual, |view, cx| {
                let doc = view
                    .documents
                    .get_mut(view.documents.active.unwrap())
                    .unwrap();
                let start = text.find(word).unwrap();
                doc.find.current = Some(start..start + word.len());
                view.find.as_ref().unwrap().reveal_current.set(true);
                cx.notify();
            });
            draw(visual);
            assert_eq!(rows(&owner, visual), [(0, 1), (3, 4)]);
            owner.read_with(visual, |view, _| {
                let (_, _, record) = view.editor_snapshot().unwrap();
                view.visible_display_map(record.as_ref())
                    .unwrap()
                    .runs(0..5)
                    .collect::<Vec<_>>()
            })
        };
        assert_eq!(reveal("bodyA", &mut visual), [0..4, 5..6]);
        let first = marks_position(&mut visual);
        assert_eq!(reveal("bodyB", &mut visual), [0..1, 2..6]);
        let second = marks_position(&mut visual);
        assert!(
            second < first,
            "closing the fold above the diagnostic must move its mark up: {first} -> {second}"
        );
    }

    #[gpui::test]
    fn preview_newline_above_a_diagnostic_marks_the_preview_row(cx: &mut TestAppContext) {
        let text = "head\nbody\nnext\nproblem\nlast\n";
        let (_tmp, owner, mut visual) = setup(cx, text.as_bytes());
        owner.update(&mut visual, |view, cx| {
            let doc = view
                .documents
                .get_mut(view.documents.active.unwrap())
                .unwrap();
            add_fold(doc.buffer.as_ref().unwrap(), &mut doc.folds, 0, 1);
            let start = text.find("problem").unwrap();
            set_diagnostic(doc, start..start + 1);
            cx.notify();
        });
        draw(&mut visual);
        let before = marks_position(&mut visual);
        mark(&owner, &mut visual, "\n");
        draw(&mut visual);
        let after = marks_position(&mut visual);
        assert!(
            after > before,
            "preview moved mark from {before} to {after}"
        );
        assert_eq!(state(&owner, &visual).0, text);
    }

    #[gpui::test]
    fn folding_above_a_diagnostic_moves_its_mark_at_the_same_display_count(
        cx: &mut TestAppContext,
    ) {
        let text = "head\nbody\nnext\nproblem\nhead2\nbody2\nlast\n";
        let (_tmp, owner, mut visual) = setup(cx, text.as_bytes());
        owner.update(&mut visual, |view, cx| {
            let doc = view
                .documents
                .get_mut(view.documents.active.unwrap())
                .unwrap();
            add_fold(doc.buffer.as_ref().unwrap(), &mut doc.folds, 4, 5);
            let start = text.find("problem").unwrap();
            set_diagnostic(doc, start..start + 1);
            cx.notify();
        });
        draw(&mut visual);
        let before = marks_position(&mut visual);
        owner.update(&mut visual, |view, cx| {
            let doc = view
                .documents
                .get_mut(view.documents.active.unwrap())
                .unwrap();
            assert!(doc.folds.remove(4));
            add_fold(doc.buffer.as_ref().unwrap(), &mut doc.folds, 0, 1);
            cx.notify();
        });
        draw(&mut visual);
        let after = marks_position(&mut visual);
        assert!(
            after < before,
            "mark remained at {after}, originally {before}"
        );
    }
}

mod bulk {
    use super::*;
    use crate::{
        fold::{FOLD_WALKS, hold_walk},
        state::folds::{DISPLAY_MAP_BUILDS, FOLD_ADOPT_VISITS},
    };
    use std::{sync::atomic::Ordering, time::Duration};

    const ALL: &str = "alt-cmd-{";
    const NONE: &str = "alt-cmd-}";
    const MANY: &str =
        "function f() {\n  if (ok) {\n    body();\n  }\n}\nfunction g() {\n  other();\n}\n";

    #[gpui::test]
    fn fold_all_key_folds_every_candidate(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, MANY.as_bytes());
        visual.simulate_keystrokes(ALL);
        visual.run_until_parked();
        assert_eq!(rows(&owner, &visual), [(0, 4), (1, 3), (5, 7)]);
    }

    #[gpui::test]
    fn fold_all_waits_for_the_tree_after_committing_marked_text(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
        select(&owner, &mut visual, vec![at(SOURCE, "body")]);
        draw(&mut visual);
        mark(&owner, &mut visual, "tiế");
        assert!(owner.read_with(&visual, |view, _| view.composition().is_some()));
        assert_eq!(state(&owner, &visual).0, SOURCE);

        visual.simulate_keystrokes(ALL);
        visual.run_until_parked();
        visual.executor().advance_clock(Duration::from_millis(16));
        visual.run_until_parked();
        assert!(owner.read_with(&visual, |view, _| view.composition().is_none()));
        assert!(state(&owner, &visual).0.contains("tiếbody"));
        assert!(inspect(&owner, &visual, |doc| doc
            .syntax
            .tree(doc.version)
            .is_some()));
        assert_eq!(
            rows(&owner, &visual),
            [(0, 2)],
            "fold the committed version"
        );
    }

    #[gpui::test]
    fn fold_all_after_typing_waits_for_the_parse_in_flight(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
        select(&owner, &mut visual, vec![at(SOURCE, "below")]);
        visual.simulate_input("x");
        let held = hold_syntax(&owner, &mut visual);
        assert!(state(&owner, &visual).0.contains("xbelow"));
        assert!(inspect(&owner, &visual, |doc| doc
            .syntax
            .tree(doc.version)
            .is_none()));
        visual.simulate_keystrokes(ALL);
        assert!(rows(&owner, &visual).is_empty());

        let result = held.run();
        owner.update(&mut visual, |view, _| {
            let doc = view
                .documents
                .get_mut(view.documents.active.unwrap())
                .unwrap();
            doc.syntax.finish(result, doc.version);
        });
        visual.run_until_parked();
        visual.executor().advance_clock(Duration::from_millis(16));
        visual.run_until_parked();
        assert_eq!(
            rows(&owner, &visual),
            [(0, 2)],
            "fold after the parse arrives"
        );
    }

    #[gpui::test]
    fn unfold_all_key_clears_every_fold(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, MANY.as_bytes());
        visual.simulate_keystrokes(ALL);
        visual.run_until_parked();
        assert_eq!(rows(&owner, &visual).len(), 3);
        visual.simulate_keystrokes(NONE);
        assert!(rows(&owner, &visual).is_empty());
    }

    #[gpui::test]
    fn fold_all_runs_off_the_ui_thread_and_applies_at_its_version(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
        let (started, release) = hold_walk();
        visual.simulate_keystrokes(ALL);
        visual.run_until_parked();
        assert!(started.load(Ordering::Relaxed));
        assert!(rows(&owner, &visual).is_empty());
        visual.simulate_keystrokes("right");
        assert_eq!(state(&owner, &visual).1, Selection::caret(1));
        release.send(()).unwrap();
        visual.run_until_parked();
        assert_eq!(rows(&owner, &visual), [(0, 2)]);
        assert_eq!(inspect(&owner, &visual, |doc| doc.version), 0);
    }

    #[gpui::test]
    fn a_stale_fold_all_result_is_requested_once_more(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
        FOLD_WALKS.set(0);
        let (_, first) = hold_walk();
        let (retry, second) = hold_walk();
        visual.simulate_keystrokes(ALL);
        visual.simulate_input(" ");
        visual.run_until_parked();
        first.send(()).unwrap();
        visual.run_until_parked();
        visual.executor().advance_clock(Duration::from_millis(16));
        visual.run_until_parked();
        assert!(retry.load(Ordering::Relaxed));
        assert!(rows(&owner, &visual).is_empty());
        visual.simulate_input(" ");
        visual.run_until_parked();
        second.send(()).unwrap();
        visual.run_until_parked();
        assert!(rows(&owner, &visual).is_empty());
        assert_eq!(FOLD_WALKS.get(), 2);
    }

    #[gpui::test]
    fn unfold_all_before_the_result_returns_supersedes_it(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
        FOLD_WALKS.set(0);
        let (_, release) = hold_walk();
        visual.simulate_keystrokes(ALL);
        visual.simulate_keystrokes(NONE);
        release.send(()).unwrap();
        visual.run_until_parked();
        assert!(rows(&owner, &visual).is_empty());
        assert_eq!(FOLD_WALKS.get(), 1);
    }

    #[gpui::test]
    fn a_manual_toggle_supersedes_an_earlier_fold_all(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, MANY.as_bytes());
        let (_, release) = hold_walk();
        visual.simulate_keystrokes(ALL);
        visual.simulate_keystrokes(FOLD);
        release.send(()).unwrap();
        visual.run_until_parked();
        assert_eq!(rows(&owner, &visual), [(0, 4)]);
    }

    #[gpui::test]
    fn a_second_fold_all_supersedes_the_first(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
        let (_, first) = hold_walk();
        let (_, second) = hold_walk();
        visual.simulate_keystrokes(ALL);
        visual.simulate_keystrokes(ALL);
        first.send(()).unwrap();
        visual.run_until_parked();
        assert!(rows(&owner, &visual).is_empty());
        second.send(()).unwrap();
        visual.run_until_parked();
        assert_eq!(rows(&owner, &visual), [(0, 2)]);
    }

    #[gpui::test]
    fn fold_all_result_for_a_closed_tab_is_dropped(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
        let id = inspect(&owner, &visual, |doc| doc.id);
        let (_, release) = hold_walk();
        visual.simulate_keystrokes(ALL);
        owner.update(&mut visual, |view, cx| view.close_document(id, cx));
        release.send(()).unwrap();
        visual.run_until_parked();
        owner.read_with(&visual, |view, _| assert!(view.documents.get(id).is_none()));
    }

    #[gpui::test]
    fn fold_all_result_for_an_inactive_tab_never_moves_the_active_viewport(
        cx: &mut TestAppContext,
    ) {
        let (temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
        let first = inspect(&owner, &visual, |doc| doc.id);
        // A body selection would have to be relocated in the owning tab.
        select(&owner, &mut visual, vec![at(SOURCE, "body")]);
        let (_, release) = hold_walk();
        visual.simulate_keystrokes(ALL);
        let path = temp.path().join("second.ts");
        std::fs::write(&path, "// other\n".repeat(100)).unwrap();
        owner.update(&mut visual, |view, cx| view.open_document(path, cx));
        visual.run_until_parked();
        assert_ne!(inspect(&owner, &visual, |doc| doc.id), first);
        owner.update(&mut visual, |view, cx| view.scroll_editor(0., 200., cx));
        draw(&mut visual);
        let before = inspect(&owner, &visual, |doc| {
            (doc.id, doc.viewport.borrow().y, doc.selections.clone())
        });
        assert!(before.1 > 0.);
        release.send(()).unwrap();
        visual.run_until_parked();
        assert_eq!(
            inspect(&owner, &visual, |doc| (
                doc.id,
                doc.viewport.borrow().y,
                doc.selections.clone()
            )),
            before
        );
        owner.read_with(&visual, |view, _| {
            let doc = view.documents.get(first).unwrap();
            assert_eq!(doc.folds.len(), 1);
            assert_eq!(
                doc.selections,
                SelectionSet::caret(SOURCE.find('\n').unwrap())
            );
        });
    }

    #[gpui::test]
    fn fold_all_result_waits_for_a_composition_that_started_during_the_walk(
        cx: &mut TestAppContext,
    ) {
        let (_temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
        FOLD_WALKS.set(0);
        let (_, release) = hold_walk();
        visual.simulate_keystrokes(ALL);
        mark(&owner, &mut visual, " ");
        release.send(()).unwrap();
        visual.run_until_parked();
        assert!(rows(&owner, &visual).is_empty());
        assert_eq!(FOLD_WALKS.get(), 1);
        visual.simulate_input(" ");
        visual.run_until_parked();
        visual.executor().advance_clock(Duration::from_millis(16));
        visual.run_until_parked();
        assert_eq!(FOLD_WALKS.get(), 2);
        assert_eq!(rows(&owner, &visual), [(0, 2)]);
        assert_eq!(state(&owner, &visual).0, format!(" {SOURCE}"));
    }

    #[gpui::test]
    fn same_version_rename_to_another_language_retries_once(cx: &mut TestAppContext) {
        let text = "{\n  \"item\": [\n    1\n  ]\n}\n";
        let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
        FOLD_WALKS.set(0);
        let (_, release) = hold_walk();
        visual.simulate_keystrokes(ALL);
        owner.update(&mut visual, |view, _| {
            view.documents
                .get_mut(view.documents.active.unwrap())
                .unwrap()
                .path
                .set_extension("json");
        });
        release.send(()).unwrap();
        visual.run_until_parked();
        assert_eq!(FOLD_WALKS.get(), 2);
        assert_eq!(rows(&owner, &visual), [(0, 4), (1, 3)]);
        assert_eq!(inspect(&owner, &visual, |doc| doc.version), 0);
    }

    #[gpui::test]
    fn fold_all_adopts_in_one_bulk_replace_and_one_build(cx: &mut TestAppContext) {
        let text = "function f() {\n  body();\n}\n".repeat(128);
        let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
        DISPLAY_MAP_BUILDS.set(0);
        FOLD_ADOPT_VISITS.set(0);
        visual.simulate_keystrokes(ALL);
        visual.run_until_parked();
        assert_eq!(rows(&owner, &visual).len(), 128);
        assert_eq!(DISPLAY_MAP_BUILDS.get(), 1);
        assert!(FOLD_ADOPT_VISITS.get() > 0 && FOLD_ADOPT_VISITS.get() <= 128);
    }

    fn caret_display_y(
        owner: &Entity<Foundation>,
        visual: &mut VisualTestContext,
    ) -> (usize, f32, f32) {
        let line =
            visual.update(|_, app| app.global::<ThemeAdapter>().scales.typography.code_md.line);
        inspect(owner, visual, |doc| {
            let row = doc
                .buffer
                .as_ref()
                .unwrap()
                .byte_to_line(doc.selections.selections[0].head);
            let display = doc.folds.map().to_display(row);
            let scene = display as f32 * line - doc.viewport.borrow().y;
            (display, scene, line)
        })
    }

    #[gpui::test]
    fn fold_all_keeps_the_primary_screen_y(cx: &mut TestAppContext) {
        let text = format!(
            "{}{}target\n{}function end() {{\n{}}}\n",
            "// lead\n".repeat(30),
            SOURCE,
            "// tail\n".repeat(60),
            "  body();\n".repeat(40),
        );
        let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
        select(&owner, &mut visual, vec![at(&text, "target")]);
        draw(&mut visual);
        let (before, _, line) = caret_display_y(&owner, &mut visual);
        owner.update(&mut visual, |view, cx| {
            view.scroll_editor(0., (before as f32 - 5.) * line, cx)
        });
        draw(&mut visual);
        let (before, y, _) = caret_display_y(&owner, &mut visual);
        visual.simulate_keystrokes(ALL);
        visual.run_until_parked();
        let (after, folded_y, _) = caret_display_y(&owner, &mut visual);
        assert_eq!(after, before - 2);
        assert_eq!(folded_y, y);
        visual.simulate_keystrokes(NONE);
        visual.run_until_parked();
        assert_eq!(caret_display_y(&owner, &mut visual).1, y);

        // When collapse would need to scroll above the document, clamp at 0.
        owner.update(&mut visual, |view, cx| view.scroll_editor(0., line, cx));
        visual.simulate_keystrokes(ALL);
        visual.run_until_parked();
        assert_eq!(inspect(&owner, &visual, |doc| doc.viewport.borrow().y), 0.);

        visual.simulate_keystrokes(NONE);
        owner.update(&mut visual, |view, cx| view.scroll_editor(0., f32::MAX, cx));
        let old_max = inspect(&owner, &visual, |doc| doc.viewport.borrow().y);
        visual.simulate_keystrokes(ALL);
        visual.run_until_parked();
        inspect(&owner, &visual, |doc| {
            let v = doc.viewport.borrow();
            assert_eq!(v.y, v.content_height - v.height);
            assert!(v.y < old_max - 2. * line);
        });
    }

    #[gpui::test]
    fn fold_all_folds_nested_children_and_adjacent_headers_separately(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, MANY.as_bytes());
        visual.simulate_keystrokes(ALL);
        visual.run_until_parked();
        inspect(&owner, &visual, |doc| {
            assert!(doc.folds.header(1).is_some());
            assert_eq!(doc.folds.map().to_buffer(1), 5);
        });
        visual.simulate_keystrokes(UNFOLD);
        assert_eq!(rows(&owner, &visual), [(1, 3), (5, 7)]);
    }

    #[gpui::test]
    fn unfold_after_fold_all_opens_one_level(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, MANY.as_bytes());
        visual.simulate_keystrokes(ALL);
        visual.run_until_parked();
        visual.simulate_keystrokes(UNFOLD);
        inspect(&owner, &visual, |doc| {
            assert_eq!(doc.folds.map().to_buffer(1), 1);
            assert!(doc.folds.map().is_hidden(2));
            assert!(doc.folds.header(5).is_some());
        });
    }

    #[gpui::test]
    fn fold_all_in_large_mode_starts_no_parse_or_walk(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
        FOLD_WALKS.set(0);
        owner.update(&mut visual, |view, _| {
            let doc = view
                .documents
                .get_mut(view.documents.active.unwrap())
                .unwrap();
            doc.mode = crate::state::file_policy::FileMode::Large {
                size_bytes: 20_000_001,
            };
            doc.syntax = Default::default();
        });
        visual.simulate_keystrokes(ALL);
        visual.run_until_parked();
        assert!(inspect(&owner, &visual, |doc| doc
            .syntax
            .tree(doc.version)
            .is_none()));
        assert!(rows(&owner, &visual).is_empty());
        assert_eq!(FOLD_WALKS.get(), 0);
    }
}

#[derive(Clone, Copy)]
pub(crate) struct PaintedChevron {
    row: usize,
    folded: bool,
    strip: Bounds<gpui::Pixels>,
    glyph: Bounds<gpui::Pixels>,
}

thread_local! {
    static PAINTED_CHEVRONS: std::cell::RefCell<Option<Vec<PaintedChevron>>> = const { std::cell::RefCell::new(None) };
}

pub(crate) fn observe_chevron(
    row: usize,
    folded: bool,
    strip: Bounds<gpui::Pixels>,
    glyph: Bounds<gpui::Pixels>,
) {
    PAINTED_CHEVRONS.with(|paint| {
        if let Some(paint) = paint.borrow_mut().as_mut() {
            paint.push(PaintedChevron {
                row,
                folded,
                strip,
                glyph,
            });
        }
    });
}

pub(crate) fn hold_newline_completion(view: &mut Foundation) {
    use crate::state::{
        completion::{MainEdit, ResolveState},
        completion_accept::AcceptItem,
    };
    overlays::completion(view, 0);
    let doc = view
        .documents
        .get_mut(view.documents.active.unwrap())
        .unwrap();
    let mut item = AcceptItem::from_list(doc.completion.showing.as_ref().unwrap(), 0).unwrap();
    Arc::make_mut(&mut item.payload).insert = "\n".into();
    item.ranges.main = MainEdit::Range(0..0);
    doc.hold_pending_accept(
        item,
        ResolveState::NotRequested,
        std::time::Duration::MAX,
        false,
    )
    .unwrap();
}

mod gutter {
    use super::*;
    use crate::{
        state::{
            completion::{MainEdit, ResolveState},
            completion_accept::AcceptItem,
            syntax::DocumentSyntax,
        },
        theme_adapter::length,
    };
    use gpui::{Modifiers, MouseButton, MouseMoveEvent, Pixels, Point, point};
    use std::time::Duration;
    use tempest_text::{Change, Transaction};

    fn arrows(visual: &mut VisualTestContext) -> Vec<PaintedChevron> {
        PAINTED_CHEVRONS.with(|paint| paint.replace(Some(Vec::new())));
        draw(visual);
        PAINTED_CHEVRONS.with(|paint| paint.take().unwrap())
    }

    fn pointer_move(visual: &mut VisualTestContext, at: Point<Pixels>) {
        visual.simulate_event(MouseMoveEvent {
            position: at,
            pressed_button: None,
            modifiers: Modifiers::default(),
        });
    }

    fn enter_editor(owner: &Entity<Foundation>, visual: &mut VisualTestContext) {
        draw(visual);
        let area = owner.read_with(visual, |view, _| view.input.bounds.unwrap().1);
        pointer_move(visual, area.origin + point(length(20.), length(20.)));
        visual.run_until_parked();
    }

    fn arrow_at(visual: &mut VisualTestContext, row: usize) -> PaintedChevron {
        arrows(visual)
            .into_iter()
            .find(|arrow| arrow.row == row)
            .expect("painted fold chevron")
    }

    fn click(visual: &mut VisualTestContext, at: Point<Pixels>) {
        visual.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
        visual.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
    }

    #[gpui::test]
    fn chevrons_arrive_with_the_syntax_job(cx: &mut TestAppContext) {
        let (_tmp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
        let job = hold_syntax(&owner, &mut visual);
        enter_editor(&owner, &mut visual);
        assert!(arrows(&mut visual).is_empty());
        let result = std::thread::spawn(move || job.run()).join().unwrap();
        owner.update(&mut visual, |view, cx| {
            let id = view.documents.active.unwrap();
            let doc = view.documents.get_mut(id).unwrap();
            doc.syntax.finish(result, doc.version);
            let ranges = doc.syntax.desired();
            view.request_syntax(id, ranges, cx);
        });
        visual.run_until_parked();
        assert!(!arrow_at(&mut visual, 0).folded);
    }

    #[gpui::test]
    fn chevron_appears_on_a_long_horizontally_scrolled_header(cx: &mut TestAppContext) {
        let text = format!("const {} = {{\n  value: 1\n}}\n", "a".repeat(20_000));
        let (_tmp, owner, mut visual) = setup(cx, text.as_bytes());
        enter_editor(&owner, &mut visual);
        owner.update(&mut visual, |view, cx| view.scroll_editor(300., 0., cx));
        draw(&mut visual);
        visual.run_until_parked();
        assert!(inspect(&owner, &visual, |doc| doc.viewport.borrow().x) >= 300.);
        assert!(!arrow_at(&mut visual, 0).folded);
    }

    #[gpui::test]
    fn gutter_and_key_agree_on_every_eligible_row(cx: &mut TestAppContext) {
        let text = "import a from 'a';\nimport b from 'b';\nconst obj = { x: {\n  field: 1\n},\n  z: 0\n}\nfunction g() {\n  body();\n}\n";
        let (_tmp, owner, mut visual) = setup(cx, text.as_bytes());
        enter_editor(&owner, &mut visual);
        let eligible = arrows(&mut visual)
            .into_iter()
            .map(|arrow| arrow.row)
            .collect::<Vec<_>>();
        assert_eq!(eligible, [0, 2, 7]);
        for row in eligible {
            let at = arrow_at(&mut visual, row).strip.center();
            click(&mut visual, at);
            let from_gutter = rows(&owner, &visual);
            assert_eq!(from_gutter.len(), 1);
            click(&mut visual, at);
            assert!(rows(&owner, &visual).is_empty());
            let header = inspect(&owner, &visual, |doc| {
                doc.buffer.as_ref().unwrap().line_to_byte(row)
            });
            select(&owner, &mut visual, vec![Selection::caret(header)]);
            visual.simulate_keystrokes(FOLD);
            visual.run_until_parked();
            assert_eq!(rows(&owner, &visual), from_gutter);
            visual.simulate_keystrokes(UNFOLD);
            assert!(rows(&owner, &visual).is_empty());
        }
    }

    #[gpui::test]
    fn folded_headers_always_show_a_chevron(cx: &mut TestAppContext) {
        let (_tmp, _owner, mut visual) = open_folded(cx);
        pointer_move(&mut visual, point(length(0.), length(0.)));
        assert!(arrow_at(&mut visual, 0).folded);
    }

    #[gpui::test]
    fn expandable_chevrons_show_only_while_hovered(cx: &mut TestAppContext) {
        let (_tmp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
        assert!(arrows(&mut visual).is_empty());
        enter_editor(&owner, &mut visual);
        assert!(!arrow_at(&mut visual, 0).folded);
        pointer_move(&mut visual, point(length(0.), length(0.)));
        assert!(arrows(&mut visual).is_empty());
    }

    #[gpui::test]
    fn chevron_keeps_the_block_closed_with_an_open_find_match(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
        find_body_and_focus_editor(&owner, &mut visual);
        enter_editor(&owner, &mut visual);
        let arrow = arrow_at(&mut visual, 0);
        assert!(!arrow.folded);
        click(&mut visual, arrow.strip.center());
        assert_fold_survives_closing_find(&owner, &mut visual);
    }

    #[gpui::test]
    fn the_full_row_height_of_the_pad_strip_is_the_target(cx: &mut TestAppContext) {
        let (_tmp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
        enter_editor(&owner, &mut visual);
        let arrow = arrow_at(&mut visual, 0);
        let top = point(arrow.strip.center().x, arrow.strip.origin.y + length(1.));
        let bottom = point(arrow.strip.center().x, arrow.strip.bottom() - length(1.));
        assert!(!arrow.glyph.contains(&top) && !arrow.glyph.contains(&bottom));
        click(&mut visual, top);
        assert_eq!(rows(&owner, &visual), [(0, 2)]);
        draw(&mut visual);
        click(&mut visual, bottom);
        assert!(rows(&owner, &visual).is_empty());
    }

    #[gpui::test]
    fn clicking_a_folded_chevron_unfolds_without_moving_the_caret(cx: &mut TestAppContext) {
        let (_tmp, owner, mut visual) = open_folded(cx);
        let below = at(SOURCE, "below");
        select(&owner, &mut visual, vec![below]);
        let arrow = arrow_at(&mut visual, 0);
        let press = arrow.strip.center();
        visual.simulate_mouse_down(press, MouseButton::Left, Modifiers::default());
        assert!(rows(&owner, &visual).is_empty());
        assert_eq!(state(&owner, &visual).1, below);
        let drag = press + point(length(100.), arrow.strip.size.height * 2.);
        visual.simulate_mouse_move(drag, MouseButton::Left, Modifiers::default());
        visual.simulate_mouse_up(drag, MouseButton::Left, Modifiers::default());
        assert_eq!(state(&owner, &visual).1, below);
        assert!(owner.read_with(&visual, |view, _| view.input.drag.is_none()));
    }

    #[gpui::test]
    fn a_queued_fold_cannot_reverse_a_later_chevron_click(cx: &mut TestAppContext) {
        let (_tmp, owner, mut visual) = open_folded(cx);
        let held = hold_syntax(&owner, &mut visual);
        visual.simulate_keystrokes(FOLD);
        assert!(inspect(&owner, &visual, |doc| doc
            .syntax
            .pending_command
            .is_some()));
        let arrow = arrow_at(&mut visual, 0);
        click(&mut visual, arrow.strip.center());
        assert!(
            rows(&owner, &visual).is_empty(),
            "the chevron opened the fold"
        );

        let result = held.run();
        owner.update(&mut visual, |view, _| {
            let doc = view
                .documents
                .get_mut(view.documents.active.unwrap())
                .unwrap();
            doc.syntax.finish(result, doc.version);
        });
        visual.executor().advance_clock(Duration::from_millis(100));
        visual.run_until_parked();
        assert!(
            rows(&owner, &visual).is_empty(),
            "the later chevron click wins"
        );
    }

    #[gpui::test]
    fn collapsing_with_a_caret_inside_relocates_only_that_caret(cx: &mut TestAppContext) {
        let (_tmp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
        select(
            &owner,
            &mut visual,
            vec![at(SOURCE, "body"), at(SOURCE, "below")],
        );
        enter_editor(&owner, &mut visual);
        let arrow = arrow_at(&mut visual, 0);
        click(&mut visual, arrow.strip.center());
        assert_eq!(rows(&owner, &visual), [(0, 2)]);
        assert_eq!(
            inspect(&owner, &visual, |doc| doc.selections.selections.clone()),
            [
                Selection::caret(SOURCE.find('\n').unwrap()),
                at(SOURCE, "below")
            ]
        );
        assert!(owner.read_with(&visual, |view, _| view.input.drag.is_none()));
    }

    #[gpui::test]
    fn clicking_a_placeholder_unfolds_it(cx: &mut TestAppContext) {
        let (_tmp, owner, mut visual) = open_folded(cx);
        let below = at(SOURCE, "below");
        select(&owner, &mut visual, vec![below]);
        draw(&mut visual);
        let capsule = placeholder(&mut visual).expect("fold capsule");
        let scale = visual.update(|w, _| w.scale_factor());
        let center = capsule.center();
        click(
            &mut visual,
            point(
                Pixels::from(center.x.as_f32() / scale),
                Pixels::from(center.y.as_f32() / scale),
            ),
        );
        assert!(rows(&owner, &visual).is_empty());
        assert_eq!(state(&owner, &visual).1, below);
    }

    #[gpui::test]
    fn chevron_click_during_composition_commits_then_rehits(cx: &mut TestAppContext) {
        let (_tmp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
        let head = mark_at_header(&owner, &mut visual, false);
        mark(&owner, &mut visual, "tiế");
        let arrow = arrow_at(&mut visual, 0);
        assert!(arrow.folded);
        assert_eq!(state(&owner, &visual).0, SOURCE);
        click(&mut visual, arrow.strip.center());
        assert_eq!(
            state(&owner, &visual).0,
            format!("{}tiế{}", &SOURCE[..head], &SOURCE[head..])
        );
        assert!(rows(&owner, &visual).is_empty());
        owner.read_with(&visual, |view, _| {
            assert!(view.composition().is_none());
            assert!(view.input.drag.is_none());
        });
    }

    #[gpui::test]
    fn chevron_click_after_a_drained_accept_inserted_a_newline_acts_on_the_row_under_the_pointer(
        cx: &mut TestAppContext,
    ) {
        let text = "prefix();\nfunction outer() {\n  if (ok) {\n    body();\n  }\n}\n";
        let (_tmp, owner, mut visual) = setup(cx, text.as_bytes());
        enter_editor(&owner, &mut visual);
        let arrow = arrow_at(&mut visual, 2);
        owner.update(&mut visual, |view, _| {
            super::overlays::completion(view, 0);
            let doc = view
                .documents
                .get_mut(view.documents.active.unwrap())
                .unwrap();
            let list = doc.completion.showing.as_ref().unwrap();
            let mut item = AcceptItem::from_list(list, 0).unwrap();
            Arc::make_mut(&mut item.payload).insert = "\n".into();
            item.ranges.main = MainEdit::Range(0..0);
            doc.hold_pending_accept(item, ResolveState::NotRequested, Duration::MAX, false)
                .unwrap();
        });
        click(&mut visual, arrow.strip.center());
        visual.run_until_parked();
        assert_eq!(state(&owner, &visual).0, format!("\n{text}"));
        assert_eq!(rows(&owner, &visual), [(2, 6)]);
        assert!(inspect(&owner, &visual, |doc| doc
            .completion
            .pending
            .is_none()));
    }

    #[test]
    fn edited_candidates_shift_or_drop_like_spans() {
        let mut buffer = Buffer::new(SOURCE);
        let mut syntax = DocumentSyntax::default();
        let language = tempest_syntax::language_for_path("a.ts").unwrap();
        syntax.set_header_windows(vec![0..buffer.len_bytes()]);
        let job = syntax
            .request(language, buffer.snapshot(), 0, Vec::new())
            .unwrap();
        syntax.finish(job.run(), 0);
        let before = syntax.candidates[0].clone();
        let stale = syntax
            .request(language, buffer.snapshot(), 0, vec![0..1])
            .unwrap();
        let mut selections = SelectionSet::default();
        let record = Transaction::new(
            vec![Change::new(0..0, "\n")],
            selections.clone(),
            selections.clone(),
        )
        .apply(&mut buffer, &mut selections)
        .unwrap();
        syntax.edited(&[record]);
        syntax.finish(stale.run(), 1);
        let after = &syntax.candidates[0];
        assert_eq!(after.start, before.start + 1);
        assert_eq!(after.end, before.end + 1);
        let closer = before.closer.unwrap();
        assert_eq!(after.closer, Some(closer.start + 1..closer.end + 1));
        let touched = after.start + 1;
        let record = Transaction::new(
            vec![Change::new(touched..touched, " ")],
            selections.clone(),
            selections.clone(),
        )
        .apply(&mut buffer, &mut selections)
        .unwrap();
        syntax.edited(&[record]);
        assert!(syntax.candidates.is_empty());
    }

    #[gpui::test]
    fn large_file_shows_no_chevrons(cx: &mut TestAppContext) {
        let (_tmp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
        owner.update(&mut visual, |view, cx| {
            let doc = view
                .documents
                .get_mut(view.documents.active.unwrap())
                .unwrap();
            doc.mode = crate::state::file_policy::FileMode::Large {
                size_bytes: 20_000_001,
            };
            doc.syntax = Default::default();
            cx.notify();
        });
        enter_editor(&owner, &mut visual);
        assert!(arrows(&mut visual).is_empty());
        assert!(inspect(&owner, &visual, |doc| doc
            .syntax
            .tree(doc.version)
            .is_none()));
    }

    #[gpui::test]
    fn the_gutter_chevron_folds_a_region(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, REGION.as_bytes());
        assert!(arrows(&mut visual).is_empty());
        enter_editor(&owner, &mut visual);
        let arrow = arrow_at(&mut visual, 0);
        assert!(!arrow.folded);
        click(&mut visual, arrow.strip.center());
        assert!(arrow_at(&mut visual, 0).folded);
        inspect(&owner, &visual, |doc| {
            let map = doc.folds.map();
            assert!(!map.is_hidden(0));
            assert!(map.is_hidden(1));
            assert!(map.is_hidden(2));
            assert_eq!(map.to_buffer(1), 3);
        });
        visual.simulate_keystrokes(UNFOLD);
        assert!(rows(&owner, &visual).is_empty());
    }
}

const REGION: &str = "//#region utilities\nbody();\n//#endregion\nbelow();\n";

#[gpui::test]
fn a_folded_region_survives_an_edit_above_it(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = open_folded_text(cx, REGION);
    edit_and_parse(&owner, &mut visual, 0..0, "above();\n");
    assert_eq!(rows(&owner, &visual), [(1, 3)]);
    inspect(&owner, &visual, |doc| {
        assert!(doc.syntax.tree(doc.version).is_some());
        assert!(doc.folds.map().is_hidden(3));
    });

    let body = "above();\n".len() + REGION.find("body").unwrap();
    edit_and_parse(&owner, &mut visual, body..body + "body".len(), "changed");
    assert_eq!(rows(&owner, &visual), [(1, 3)]);
    inspect(&owner, &visual, |doc| {
        assert!(doc.syntax.tree(doc.version).is_some());
        assert!(
            doc.folds
                .suspect_windows(doc.buffer.as_ref().unwrap())
                .is_empty()
        );
    });
}

#[gpui::test]
fn a_folded_region_is_removed_when_its_end_marker_is_deleted(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = open_folded_text(cx, REGION);
    let marker = "//#endregion";
    let start = REGION.find(marker).unwrap();
    owner.update(&mut visual, |view, cx| {
        let id = view.documents.active.unwrap();
        let doc = view.documents.get_mut(id).unwrap();
        edit_fold_document(doc, start..start + marker.len(), "");
        assert!(doc.folds.header(0).is_some());
        assert!(
            !doc.folds
                .suspect_windows(doc.buffer.as_ref().unwrap())
                .is_empty()
        );
        let windows = doc.syntax.desired();
        view.request_syntax(id, windows, cx);
    });
    visual.run_until_parked();
    assert!(rows(&owner, &visual).is_empty());
    assert!(inspect(&owner, &visual, |doc| doc
        .syntax
        .tree(doc.version)
        .is_some()));
}

#[gpui::test]
fn deleting_a_folded_block_in_one_pane_removes_the_fold_in_the_other(cx: &mut TestAppContext) {
    use crate::state::editor_groups::Axis;

    let (_temp, owner, mut visual) = open_folded_text(cx, REGION);
    let marker = "//#endregion";
    let start = REGION.find(marker).unwrap();
    let (id, parked) = owner.update(&mut visual, |view, cx| {
        let id = view.documents.active.unwrap();
        let groups = &mut view.documents.groups;
        let parked = groups.focused();
        let live = groups.split(parked, Axis::Horizontal);
        groups.focus(live);
        view.documents.switch(id);
        let doc = view.documents.get_mut(id).unwrap();
        doc.folds.clear();
        edit_fold_document(doc, start..start + marker.len(), "");
        assert!(doc.view_of(parked).folds.header(0).is_some());
        assert!(
            !doc.view_of(parked)
                .folds
                .suspect_windows(doc.buffer.as_ref().unwrap())
                .is_empty()
        );
        let windows = doc.syntax.desired();
        view.request_syntax(id, windows, cx);
        (id, parked)
    });
    visual.run_until_parked();
    owner.read_with(&visual, |view, _| {
        let doc = view.documents.get(id).unwrap();
        assert!(doc.syntax.tree(doc.version).is_some());
        assert!(doc.view_of(parked).folds.is_empty());
    });
}

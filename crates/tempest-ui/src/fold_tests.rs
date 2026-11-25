use crate::{
    foundation::Foundation,
    input::tests::{setup, state},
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
    let (temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
    visual.simulate_keystrokes(FOLD);
    visual.run_until_parked();
    assert_eq!(rows(&owner, &visual), [(0, 2)]);
    (temp, owner, visual)
}

fn finish_draw(owner: &Entity<Foundation>, visual: &mut VisualTestContext, expected: Selection) {
    draw(visual);
    assert_eq!(state(owner, visual).1, expected);
    assert!(rows(owner, visual).is_empty(), "the reveal must be durable");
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
    assert!(placeholder(&mut visual).is_some());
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

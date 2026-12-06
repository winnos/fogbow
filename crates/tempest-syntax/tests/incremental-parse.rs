use proptest::prelude::*;
use tempest_syntax::{SyntaxState, language_for_path};
use tempest_text::{Buffer, Change, SelectionSet, Transaction};
use tree_sitter::Node;

fn assert_same_tree(actual: Node<'_>, expected: Node<'_>) {
    assert_eq!(actual.kind(), expected.kind());
    assert_eq!(actual.byte_range(), expected.byte_range());
    assert_eq!(actual.start_position(), expected.start_position());
    assert_eq!(actual.end_position(), expected.end_position());
    assert_eq!(actual.is_missing(), expected.is_missing());
    assert_eq!(actual.is_error(), expected.is_error());
    assert_eq!(actual.child_count(), expected.child_count());
    for index in 0..actual.child_count() {
        assert_eq!(
            actual.field_name_for_child(index as u32),
            expected.field_name_for_child(index as u32)
        );
        assert_same_tree(actual.child(index).unwrap(), expected.child(index).unwrap());
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]
    #[test]
    fn incremental_reparse_equals_full_parse(
        operations in prop::collection::vec((any::<usize>(), any::<usize>(), 0usize..8, any::<bool>()), 1..45)
    ) {
        let fragments = ["", "/*", "*/", "\nconst tiếng = '😀';\n", "<div/>", "{}", "\n\n", "é"];
        for path in ["a.ts", "a.tsx", "a.jsx", "a.json"] {
            let language = language_for_path(path).unwrap();
            let mut buffer = Buffer::new("const hello: string = 'tiếng 😀';\n// comment\nconst view = <div/>;\n");
            let mut state = SyntaxState::new(language, &buffer).unwrap();
            let mut selections = SelectionSet::caret(0);
            for &(a, b, fragment, multi) in &operations {
                let text = buffer.to_string();
                let boundaries: Vec<_> = text.char_indices().map(|(index, _)| index)
                    .chain(std::iter::once(text.len())).collect();
                let start = boundaries[a % boundaries.len()];
                let end = boundaries[b % boundaries.len()].max(start);
                let mut changes = vec![Change::new(start..end, fragments[fragment])];
                if multi {
                    changes.push(Change::new(text.len()..text.len(), "\n// cuối 😀\n"));
                }
                let tx = Transaction::new(changes, selections.clone(), SelectionSet::caret(0));
                let record = tx.apply(&mut buffer, &mut selections).unwrap();
                state.apply(&record);
                state.reparse(&buffer);
                let full = SyntaxState::new(language, &buffer).unwrap();
                assert_same_tree(state.tree().root_node(), full.tree().root_node());
                // Undo is another applied record, with sequentially valid ranges.
                let undo = record.invert().apply(&mut buffer, &mut selections).unwrap();
                state.apply(&undo);
                state.reparse(&buffer);
                let full = SyntaxState::new(language, &buffer).unwrap();
                assert_same_tree(state.tree().root_node(), full.tree().root_node());
                let redo = undo.invert().apply(&mut buffer, &mut selections).unwrap();
                state.apply(&redo);
                state.reparse(&buffer);
            }
        }
    }
}

#[test]
fn syntax_state_is_send() {
    fn assert_send<T: Send>() {}
    assert_send::<SyntaxState>();
}

#[test]
fn parse_runs_on_a_spawned_thread_and_returns_a_tree() {
    let buffer = Buffer::new(&"const tiếng = '😀';\n".repeat(400));
    let original = std::thread::current().id();
    let (worker, state) = std::thread::spawn(move || {
        let state = SyntaxState::new(language_for_path("a.ts").unwrap(), &buffer).unwrap();
        (std::thread::current().id(), state)
    })
    .join()
    .unwrap();
    assert_ne!(worker, original);
    assert!(!state.tree().root_node().has_error());
    assert_eq!(state.tree().root_node().named_child_count(), 400);
}

#[test]
fn incremental_reparse_consumes_all_sequential_multiline_edits() {
    let language = language_for_path("a.ts").unwrap();
    let mut buffer = Buffer::new("const a = 1;\nconst b = 2;\n");
    let mut state = SyntaxState::new(language, &buffer).unwrap();
    let mut selections = SelectionSet::caret(0);
    let record = Transaction::new(
        vec![
            Change::new(0..0, "// 😀\n"),
            Change::new(10..11, "'tiếng'"),
            Change::new(24..24, "\nconst c = true;\n"),
        ],
        selections.clone(),
        selections.clone(),
    )
    .apply(&mut buffer, &mut selections)
    .unwrap();
    state.apply(&record);
    state.reparse(&buffer);
    let full = SyntaxState::new(language, &buffer).unwrap();
    assert_same_tree(state.tree().root_node(), full.tree().root_node());
}

#[test]
fn closing_a_comment_in_malformed_code_matches_a_fresh_parse() {
    let language = language_for_path("a.ts").unwrap();
    for source in [
        "g='x\nt/*'/x\n//",
        "g='😀\nt/*'/😀\n//",
        "g='😀\r\nt/*'/😀\r\n//",
    ] {
        let mut buffer = Buffer::new(source);
        let mut state = SyntaxState::new(language, &buffer).unwrap();
        let mut selections = SelectionSet::caret(0);
        let start = buffer.to_string().rfind("//").unwrap();
        let mut record = Transaction::new(
            vec![Change::new(start..start, "*/")],
            selections.clone(),
            selections.clone(),
        )
        .apply(&mut buffer, &mut selections)
        .unwrap();
        for step in 0..3 {
            if step > 0 {
                record = record.invert().apply(&mut buffer, &mut selections).unwrap();
            }
            state.apply(&record);
            state.reparse(&buffer);
            let full = SyntaxState::new(language, &buffer).unwrap();
            assert_same_tree(state.tree().root_node(), full.tree().root_node());
        }
    }
}

#[test]
fn an_implicit_semicolon_keeps_its_trailing_comment_after_edit_undo_and_redo() {
    use tempest_syntax::structure::ancestor_ranges;
    let language = language_for_path("a.jsx").unwrap();
    let mut buffer = Buffer::new("c\nconst g=<v/>//\n{}//");
    let mut state = SyntaxState::new(language, &buffer).unwrap();
    let mut selections = SelectionSet::caret(0);
    let mut record = Transaction::new(
        vec![Change::new(19..19, "''")],
        selections.clone(),
        selections.clone(),
    )
    .apply(&mut buffer, &mut selections)
    .unwrap();
    for phase in ["edit", "undo", "redo"] {
        if phase != "edit" {
            record = record.invert().apply(&mut buffer, &mut selections).unwrap();
        }
        state.apply(&record);
        state.reparse(&buffer);
        let full = SyntaxState::new(language, &buffer).unwrap();
        assert!(!state.tree().root_node().has_error(), "{phase}");
        assert!(!full.tree().root_node().has_error(), "{phase}");
        assert_eq!(
            ancestor_ranges(&state.snapshot(), 8..9),
            vec![8..9, 8..14, 2..16, 0..buffer.len_bytes()],
            "{phase} must keep the comment inside the declaration"
        );
        assert_eq!(
            ancestor_ranges(&state.snapshot(), 8..9),
            ancestor_ranges(&full.snapshot(), 8..9),
            "{phase}"
        );
        assert_same_tree(state.tree().root_node(), full.tree().root_node());
    }
}

#[test]
fn aligning_a_python_else_clause_reuses_unchanged_syntax_after_error_recovery() {
    let language = language_for_path("training.py").unwrap();
    let mut buffer = Buffer::new(
        "from collections import defaultdict\n\nclass Model:\n    def train(self, active):\n        if active:\n            return 1\n            else\n            return 0\n",
    );
    let mut state = SyntaxState::new(language, &buffer).unwrap();
    assert!(state.tree().root_node().has_error());
    let unchanged = state.tree().root_node().named_child(0).unwrap();
    assert_eq!(unchanged.kind(), "import_from_statement");
    let unchanged_id = unchanged.id();

    let start = buffer.to_string().find("            else").unwrap();
    let mut selections = SelectionSet::caret(start);
    let record = Transaction::new(
        vec![Change::new(
            start..start + "            else".len(),
            "        else:",
        )],
        selections.clone(),
        selections.clone(),
    )
    .apply(&mut buffer, &mut selections)
    .unwrap();
    state.apply(&record);
    state.reparse(&buffer);
    let fresh = SyntaxState::new(language, &buffer).unwrap();
    let root = state.tree().root_node();
    assert!(!root.has_error());
    assert_same_tree(root, fresh.tree().root_node());
    assert_eq!(root.named_child(0).unwrap().id(), unchanged_id);

    let undone = record.invert().apply(&mut buffer, &mut selections).unwrap();
    state.apply(&undone);
    state.reparse(&buffer);
    let fresh = SyntaxState::new(language, &buffer).unwrap();
    assert!(state.tree().root_node().has_error());
    assert_same_tree(state.tree().root_node(), fresh.tree().root_node());
}

use fogbow_text::{Buffer, Selection, SelectionSet};
use serde_json::{Value, json};

use super::{clipboard, clipboard_history};

#[test]
fn legacy_clipboard_metadata_pastes_whole_lines_and_copy_writes_the_new_key() {
    let mut buffer = Buffer::new("second\n");
    let mut selections = SelectionSet {
        selections: vec![Selection::caret(3)],
    };
    let text = "first\n";
    let legacy = json!({"tempest_lines": 1, "text": text}).to_string();
    clipboard::paste(&buffer, &selections, text, Some(&legacy))
        .unwrap()
        .apply(&mut buffer, &mut selections)
        .unwrap();
    assert_eq!(buffer.to_string(), "first\nsecond\n");

    let (text, metadata, _) = clipboard::copy(
        &buffer,
        &SelectionSet {
            selections: vec![Selection::caret(3)],
        },
    )
    .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&metadata.unwrap()).unwrap(),
        json!({"fogbow_lines": 1, "text": text})
    );
}

#[test]
fn legacy_clipboard_history_join_preserves_lines_and_writes_the_new_key() {
    let mut history = clipboard_history::Model::new(2);
    for text in ["second\n", "first\n"] {
        history.push(
            text,
            Some(json!({"tempest_lines": 1, "text": text}).to_string()),
        );
    }
    let entries = history.entries().collect::<Vec<_>>();
    let (text, metadata) = clipboard_history::join(&entries);
    assert_eq!(text, "first\nsecond\n");
    assert_eq!(
        serde_json::from_str::<Value>(&metadata.unwrap()).unwrap(),
        json!({"fogbow_lines": 2, "text": text})
    );
}

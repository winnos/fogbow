use proptest::prelude::*;
use tempest_text::{Buffer, LineEnding, TextError};

fn text() -> impl Strategy<Value = String> {
    prop::collection::vec(
        prop_oneof![6 => any::<char>(), 2 => Just('\n'), 1 => Just('\r'), 1 => Just('\u{301}')],
        0..48,
    )
    .prop_map(|chars| chars.into_iter().collect())
}

fn boundary(text: &str, index: usize) -> usize {
    text.char_indices()
        .map(|(byte, _)| byte)
        .chain([text.len()])
        .nth(index % (text.chars().count() + 1))
        .unwrap()
}

proptest! {
    #[test]
    fn buffer_insert_delete_matches_string_model(
        initial in text(), operations in prop::collection::vec((any::<usize>(), any::<usize>(), text()), 1..64)
    ) {
        let mut model = initial.replace("\r\n", "\n");
        let mut buffer = Buffer::new(&initial);
        let snapshot = buffer.snapshot();
        let before = model.clone();
        for (a, b, inserted) in operations {
            let start = boundary(&model, a);
            let end = boundary(&model, b);
            let range = start.min(end)..start.max(end);
            buffer.delete(range.clone()).unwrap();
            model.replace_range(range.clone(), "");
            buffer.insert(range.start, &inserted).unwrap();
            model.insert_str(range.start, &inserted.replace("\r\n", "\n"));
            prop_assert_eq!(buffer.to_string(), model.as_str());
            prop_assert_eq!(buffer.len_bytes(), model.len());
            prop_assert_eq!(buffer.chunks(0..buffer.len_bytes()).unwrap().collect::<String>(), model.as_str());
        }
        prop_assert_eq!(snapshot.to_string(), before);
    }

    #[test]
    fn line_byte_index_roundtrip(input in text()) {
        let buffer = Buffer::new(&input);
        let model = input.replace("\r\n", "\n");
        let starts: Vec<_> = std::iter::once(0).chain(model.match_indices('\n').map(|(i, _)| i + 1)).collect();
        prop_assert_eq!(buffer.line_count(), starts.len());
        for (line, byte) in starts.iter().enumerate() {
            prop_assert_eq!(buffer.line_to_byte(line), *byte);
            prop_assert_eq!(buffer.byte_to_line(*byte), line);
            let end = starts.get(line + 1).copied().unwrap_or(model.len());
            prop_assert_eq!(buffer.line(line).unwrap().to_string(), &model[*byte..end]);
        }
        for byte in 0..=model.len() {
            prop_assert_eq!(buffer.byte_to_line(byte), model.as_bytes()[..byte].iter().filter(|b| **b == b'\n').count());
        }
    }
}

#[test]
fn crlf_detected_normalised_and_restored() {
    let mut buffer = Buffer::new("tiếng\r\nViệt 😀\r\n");
    assert_eq!(buffer.line_ending(), LineEnding::Crlf);
    assert_eq!(buffer.to_string(), "tiếng\nViệt 😀\n");
    buffer.insert(buffer.len_bytes(), "thêm\r\ndòng\n").unwrap();
    assert_eq!(buffer.serialize(), "tiếng\r\nViệt 😀\r\nthêm\r\ndòng\r\n");
    assert_eq!(Buffer::new("a\nb\n").serialize(), "a\nb\n");
    assert_eq!(Buffer::new("a\rb").to_string(), "a\rb");
    assert_eq!(Buffer::new("").line_count(), 1);
}

#[test]
fn invalid_byte_ranges_are_rejected_without_mutating_text() {
    let mut buffer = Buffer::new("a😀b");
    assert_eq!(
        buffer.insert(2, "x"),
        Err(TextError::NotCharBoundary { offset: 2 })
    );
    assert!(buffer.delete(0..99).is_err());
    assert!(buffer.delete(5..1).is_err());
    assert!(buffer.slice(1..3).is_err());
    assert_eq!(buffer.to_string(), "a😀b");
    assert_eq!(buffer.slice(1..5).unwrap().to_string(), "😀");
    assert_eq!(buffer.line_to_byte(usize::MAX), buffer.len_bytes());
    assert_eq!(buffer.byte_to_line(usize::MAX), 0);
}

#[test]
fn chunk_reads_cross_rope_nodes_and_preserve_snapshot_text() {
    let original = "😀tiếng\n".repeat(4096);
    let mut buffer = Buffer::new(&original);
    assert!(buffer.chunks(0..buffer.len_bytes()).unwrap().count() > 1);
    let snapshot = buffer.snapshot();
    let range = 4..original.len() - 1;
    assert_eq!(
        buffer.chunks(range.clone()).unwrap().collect::<String>(),
        original[range]
    );
    buffer.delete(0..buffer.len_bytes()).unwrap();
    assert!(buffer.is_empty());
    assert_eq!(snapshot.to_string(), original);
}

use proptest::prelude::*;
use tempest_text::{Buffer, BytePoint, Utf16Point};

fn text() -> impl Strategy<Value = String> {
    prop::collection::vec(
        prop_oneof![
            5 => any::<char>(), 2 => Just('\n'), 1 => Just('😀'),
            1 => Just('𐐷'), 1 => Just('中'), 1 => Just('ệ'), 1 => Just('\u{301}'),
        ],
        0..160,
    )
    .prop_map(|chars| chars.into_iter().collect())
}

fn byte_boundaries(text: &str) -> impl Iterator<Item = usize> + '_ {
    text.char_indices()
        .map(|(byte, _)| byte)
        .chain([text.len()])
}

proptest! {
    #[test]
    fn utf16_position_roundtrip(input in text()) {
        let buffer = Buffer::new(&input);
        let model = input.replace("\r\n", "\n");
        for byte in byte_boundaries(&model) {
            let prefix = &model[..byte];
            let row = prefix.bytes().filter(|b| *b == b'\n').count();
            let start = prefix.rfind('\n').map_or(0, |index| index + 1);
            let expected = Utf16Point { row, column: model[start..byte].encode_utf16().count() };
            prop_assert_eq!(buffer.byte_to_utf16_position(byte), expected);
            prop_assert_eq!(buffer.utf16_position_to_byte(expected), byte);
        }
    }

    #[test]
    fn utf8_position_roundtrip(input in text()) {
        let buffer = Buffer::new(&input);
        let model = input.replace("\r\n", "\n");
        for byte in byte_boundaries(&model) {
            let prefix = &model[..byte];
            let row = prefix.bytes().filter(|b| *b == b'\n').count();
            let column = prefix.rfind('\n').map_or(byte, |index| byte - index - 1);
            let expected = BytePoint { row, column };
            prop_assert_eq!(buffer.byte_to_utf8_position(byte), expected);
            prop_assert_eq!(buffer.utf8_position_to_byte(expected), byte);
        }
    }

    #[test]
    fn global_utf16_offset_roundtrip(input in text()) {
        let buffer = Buffer::new(&input);
        let model = input.replace("\r\n", "\n");
        for byte in byte_boundaries(&model) {
            let expected = model[..byte].encode_utf16().count();
            prop_assert_eq!(buffer.byte_to_utf16_offset(byte), expected);
            prop_assert_eq!(buffer.utf16_offset_to_byte(expected), byte);
        }
        let mut offset = 0;
        for (byte, character) in model.char_indices() {
            if character.len_utf16() == 2 {
                prop_assert_eq!(buffer.utf16_offset_to_byte(offset + 1), byte);
            }
            for continuation in 1..character.len_utf8() {
                prop_assert_eq!(buffer.byte_to_utf16_offset(byte + continuation), offset);
            }
            offset += character.len_utf16();
        }
    }
}

#[test]
fn out_of_range_position_clamps() {
    let buffer = Buffer::new("a😀\n中e\u{301}\n");
    let eof = buffer.len_bytes();
    for row in [3, usize::MAX] {
        assert_eq!(
            buffer.utf8_position_to_byte(BytePoint {
                row,
                column: usize::MAX
            }),
            eof
        );
        assert_eq!(
            buffer.utf16_position_to_byte(Utf16Point {
                row,
                column: usize::MAX
            }),
            eof
        );
    }
    assert_eq!(
        buffer.utf8_position_to_byte(BytePoint {
            row: 0,
            column: usize::MAX
        }),
        5
    );
    assert_eq!(
        buffer.utf16_position_to_byte(Utf16Point {
            row: 0,
            column: usize::MAX
        }),
        5
    );
    assert_eq!(
        buffer.utf8_position_to_byte(BytePoint { row: 0, column: 3 }),
        1
    );
    assert_eq!(
        buffer.utf16_position_to_byte(Utf16Point { row: 0, column: 2 }),
        1
    );
    assert_eq!(buffer.utf16_offset_to_byte(2), 1);
    assert_eq!(buffer.utf16_offset_to_byte(usize::MAX), eof);
    assert_eq!(buffer.byte_to_utf16_offset(usize::MAX), 8);
    assert_eq!(
        buffer.byte_to_utf8_position(usize::MAX),
        BytePoint { row: 2, column: 0 }
    );
    assert_eq!(
        buffer.byte_to_utf16_position(usize::MAX),
        Utf16Point { row: 2, column: 0 }
    );
    assert_eq!(
        buffer.byte_to_utf8_position(3),
        BytePoint { row: 0, column: 1 }
    );
    assert_eq!(
        buffer.byte_to_utf16_position(3),
        Utf16Point { row: 0, column: 1 }
    );
    let empty = Buffer::default();
    assert_eq!(empty.utf16_offset_to_byte(usize::MAX), 0);
    assert_eq!(
        empty.utf8_position_to_byte(BytePoint {
            row: 0,
            column: usize::MAX
        }),
        0
    );
    assert_eq!(
        empty.utf16_position_to_byte(Utf16Point {
            row: 0,
            column: usize::MAX
        }),
        0
    );
}

#[test]
fn global_offsets_include_newlines_and_astral_text_before_an_ime_range() {
    let text = "😀前\ntiếng e\u{301} 🇻🇳\n𐐷";
    let buffer = Buffer::new(text);
    let start = text.find("tiếng").unwrap();
    let end = start + "tiếng".len();
    let utf16_range = buffer.byte_to_utf16_offset(start)..buffer.byte_to_utf16_offset(end);
    assert_eq!(utf16_range, 4..9);
    assert_eq!(buffer.utf16_offset_to_byte(utf16_range.start), start);
    assert_eq!(buffer.utf16_offset_to_byte(utf16_range.end), end);
    assert_eq!(
        buffer.byte_to_utf16_position(start),
        Utf16Point { row: 1, column: 0 }
    );
}

#[test]
fn conversions_cross_rope_chunk_boundaries() {
    let text = "😀ệ中e\u{301}\n".repeat(8192);
    let buffer = Buffer::new(&text);
    let row = 7000;
    let byte = row * "😀ệ中e\u{301}\n".len() + "😀ệ中".len();
    assert_eq!(
        buffer.byte_to_utf16_position(byte),
        Utf16Point { row, column: 4 }
    );
    assert_eq!(
        buffer.utf16_position_to_byte(Utf16Point { row, column: 4 }),
        byte
    );
    assert_eq!(buffer.byte_to_utf16_offset(byte), row * 7 + 4);
    assert_eq!(buffer.utf16_offset_to_byte(row * 7 + 4), byte);
}

#[test]
fn line_col_counts_characters_not_bytes() {
    let buffer = Buffer::new("á😀e\u{301}\t\r\n中");
    for (byte, expected) in [
        (0, (1, 1)),
        (2, (1, 2)),
        (6, (1, 3)),
        (7, (1, 4)),
        (9, (1, 5)),
        (10, (1, 6)),
        (11, (2, 1)),
        (14, (2, 2)),
        (1, (1, 1)),
        (3, (1, 2)),
        (usize::MAX, (2, 2)),
    ] {
        assert_eq!(buffer.line_col(byte), expected, "byte {byte}");
    }
    assert_eq!(Buffer::new("").line_col(0), (1, 1));
    let long = Buffer::new(&"😀".repeat(100_000));
    assert_eq!(long.line_col(400_000), (1, 100_001));
}

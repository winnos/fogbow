use tempest_json::{LineIndex, Position};

#[test]
fn ascii_and_eof_positions_are_zero_based() {
    let index = LineIndex::new("a\nbc");
    assert_eq!(index.position(0), position(0, 0, 0));
    assert_eq!(index.position(1), position(0, 1, 1));
    assert_eq!(index.position(2), position(1, 0, 0));
    assert_eq!(index.position(4), position(1, 2, 2));
    assert_eq!(index.position(10), position(1, 2, 2));
    assert_eq!(index.offset(1, 2), Some(4));
    assert_eq!(index.offset(1, 3), None);
    assert_eq!(index.offset(2, 0), None);
}

#[test]
fn unicode_separates_utf8_and_utf16_columns() {
    let index = LineIndex::new("é😀z");
    assert_eq!(index.position(1), position(0, 0, 0));
    assert_eq!(index.position(2), position(0, 2, 1));
    assert_eq!(index.position(5), position(0, 2, 1));
    assert_eq!(index.position(6), position(0, 6, 3));
    assert_eq!(index.position(7), position(0, 7, 4));
    assert_eq!(index.offset(0, 1), Some(2));
    assert_eq!(index.offset(0, 2), None);
    assert_eq!(index.offset(0, 3), Some(6));
}

#[test]
fn crlf_and_lone_cr_are_line_breaks_without_columns() {
    let index = LineIndex::new("a\r\né\rb\n");
    assert_eq!(index.position(1), position(0, 1, 1));
    assert_eq!(index.position(2), position(0, 1, 1));
    assert_eq!(index.offset(0, 1), Some(1));
    assert_eq!(index.offset(0, 2), None);
    assert_eq!(index.position(3), position(1, 0, 0));
    assert_eq!(index.position(5), position(1, 2, 1));
    assert_eq!(index.position(6), position(2, 0, 0));
    assert_eq!(index.position(8), position(3, 0, 0));
    assert_eq!(index.offset(3, 0), Some(8));
}

#[test]
fn leading_bom_keeps_its_bytes_and_uses_no_columns() {
    let index = LineIndex::new("\u{feff}é\n\u{feff}");
    assert_eq!(index.position(0), position(0, 0, 0));
    assert_eq!(index.position(2), position(0, 0, 0));
    assert_eq!(index.position(3), position(0, 0, 0));
    assert_eq!(index.position(5), position(0, 2, 1));
    assert_eq!(index.position(9), position(1, 3, 1));
    assert_eq!(index.offset(0, 0), Some(3));
    assert_eq!(index.offset(1, 0), Some(6));
    assert_eq!(LineIndex::new("\u{feff}").offset(0, 0), Some(3));
}

#[test]
fn every_character_boundary_round_trips_to_its_canonical_byte_offset() {
    for source in ["", "one\n\ntwo", "é\r😀\n", "a\r\n", "\u{feff}é\r\n😀\r"] {
        let index = LineIndex::new(source);
        for offset in (0..=source.len()).filter(|&offset| source.is_char_boundary(offset)) {
            let current = index.position(offset);
            let canonical = if offset == 0 && source.starts_with('\u{feff}') {
                3
            } else if source.as_bytes().get(offset) == Some(&b'\n')
                && offset > 0
                && source.as_bytes()[offset - 1] == b'\r'
            {
                offset - 1
            } else {
                offset
            };
            assert_eq!(
                index.offset(current.line, current.utf16_column),
                Some(canonical)
            );
        }
    }
}

fn position(line: u32, utf8_column: u32, utf16_column: u32) -> Position {
    Position {
        line,
        utf8_column,
        utf16_column,
    }
}

use super::*;
use tempest_lsp::sync::{Position, Range as ProtocolRange};
use tempest_text::{Change, SelectionSet, Transaction};
fn batch(server: u64, severity: u32, start: usize, end: usize) -> Batch {
    Batch {
        server: ServerId(server),
        uri: "file:///a.ts".into(),
        version: Some(300),
        diagnostics: vec![tempest_lsp::diagnostics::Diagnostic {
            range: ProtocolRange {
                start: Position {
                    line: 0,
                    character: start,
                },
                end: Position {
                    line: 0,
                    character: end,
                },
            },
            severity: Some(severity),
            tags: Vec::new(),
            source: Some("typescript".into()),
            code: Some(serde_json::json!(2322)),
            message: "Type 'string' is not assignable.\n  More details".into(),
            data: None,
        }],
    }
}
fn target() -> Target {
    let mut store = Diagnostics::default();
    store.receive(
        batch(1, 1, 0, 3),
        9,
        9,
        &Buffer::new("abc"),
        Encoding::Utf16,
    );
    Target {
        related: Vec::new(),
        document: 1,
        version: 9,
        diagnostic: store.entries[0].clone(),
        bounds: Rect {
            x: 120.,
            y: 50.,
            width: 30.,
            height: 20.,
        },
    }
}
#[test]
fn deprecated_and_unnecessary_tags_combine() {
    for (tags, unnecessary, deprecated) in [
        (vec![1], true, false),
        (vec![2], false, true),
        (vec![1, 2], true, true),
        (vec![], false, false),
    ] {
        let mut value = batch(1, 1, 0, 1);
        value.diagnostics[0].tags = tags;
        let mut store = Diagnostics::default();
        store.receive(value, 0, 0, &Buffer::new("abc"), Encoding::Utf16);
        assert_eq!(
            (store.entries[0].unnecessary, store.entries[0].deprecated),
            (unnecessary, deprecated)
        );
    }
}
#[test]
fn revision_changes_on_receive_edit_server_removal_and_clear() {
    let mut buffer = Buffer::new("abc");
    let mut store = Diagnostics::default();
    let mut previous = store.revision;
    store.receive(batch(1, 1, 1, 2), 0, 0, &buffer, Encoding::Utf16);
    assert_ne!(store.revision, previous);
    previous = store.revision;
    let mut selections = SelectionSet::caret(0);
    let tx = Transaction::new(
        vec![Change::new(0..0, "x")],
        selections.clone(),
        selections.clone(),
    );
    store.edited(&[tx.apply(&mut buffer, &mut selections).unwrap()]);
    assert_ne!(store.revision, previous);
    previous = store.revision;
    store.remove_server(ServerId(1));
    assert!(store.entries.is_empty());
    assert_ne!(store.revision, previous);
    store.receive(batch(2, 2, 0, 1), 0, 0, &buffer, Encoding::Utf16);
    previous = store.revision;
    store.clear();
    assert!(store.entries.is_empty());
    assert_ne!(store.revision, previous);
}
#[test]
fn an_edit_that_touches_no_entry_keeps_the_revision() {
    let mut buffer = Buffer::new("abc tail");
    let mut store = Diagnostics::default();
    store.receive(batch(1, 1, 0, 2), 0, 0, &buffer, Encoding::Utf16);
    let before = store.revision;
    let mut selections = SelectionSet::caret(8);
    let tx = Transaction::new(
        vec![Change::new(8..8, "x")],
        selections.clone(),
        selections.clone(),
    );
    store.edited(&[tx.apply(&mut buffer, &mut selections).unwrap()]);
    assert_eq!(store.revision, before);
}
#[test]
fn diagnostics_for_stale_version_are_dropped() {
    let buffer = Buffer::new("abc");
    let mut store = Diagnostics::default();
    assert!(store.receive(batch(1, 1, 0, 2), 9, 9, &buffer, Encoding::Utf16));
    let before = store.entries.clone();
    let mut empty = batch(1, 1, 0, 1);
    empty.diagnostics.clear();
    assert!(!store.receive(empty.clone(), 8, 9, &buffer, Encoding::Utf16));
    assert_eq!(store.entries, before);
    // Protocol counter300 is deliberately unrelated to local counter9.
    empty.version = None;
    assert!(store.receive(empty, 8, 9, &buffer, Encoding::Utf16));
    assert!(store.entries.is_empty());
}
#[test]
fn diagnostic_ranges_shift_across_later_edits() {
    let mut buffer = Buffer::new("😀abc tail");
    let mut store = Diagnostics::default();
    store.receive(batch(1, 1, 2, 5), 0, 0, &buffer, Encoding::Utf16);
    assert_eq!(store.entries[0].range, 4..7);
    let mut selection = SelectionSet::caret(0);
    for (range, text, expected) in [
        (0..0, "tiếng ", 12..15),
        (13..13, "X", 12..16),
        (0..2, "", 10..14),
    ] {
        let tx = Transaction::new(
            vec![Change::new(range, text)],
            selection.clone(),
            selection.clone(),
        );
        let record = tx.apply(&mut buffer, &mut selection).unwrap();
        store.edited(&[record]);
        assert_eq!(store.entries[0].range, expected);
    }
    let range = store.entries[0].range.clone();
    let tx = Transaction::new(
        vec![Change::new(range, "")],
        selection.clone(),
        selection.clone(),
    );
    store.edited(&[tx.apply(&mut buffer, &mut selection).unwrap()]);
    assert!(store.entries.is_empty());
}
#[test]
fn empty_batch_clears_only_its_server_and_highest_severity_wins() {
    let buffer = Buffer::new("abc\ndef");
    let mut store = Diagnostics::default();
    store.receive(batch(1, 4, 0, 2), 0, 0, &buffer, Encoding::Utf16);
    store.receive(batch(2, 2, 1, 3), 0, 0, &buffer, Encoding::Utf16);
    assert_eq!(
        gutter_marker(&store.entries, &buffer, 0),
        Some(Severity::Warning)
    );
    store.receive(batch(3, 1, 0, 1), 0, 0, &buffer, Encoding::Utf16);
    assert_eq!(
        gutter_marker(&store.entries, &buffer, 0),
        Some(Severity::Error)
    );
    let mut empty = batch(3, 1, 0, 0);
    empty.diagnostics.clear();
    store.receive(empty, 0, 0, &buffer, Encoding::Utf16);
    assert_eq!(store.entries.len(), 2);
    assert_eq!(
        gutter_marker(&store.entries, &buffer, 0),
        Some(Severity::Warning)
    );
    assert_eq!(gutter_marker(&store.entries, &buffer, 1), None);
}
#[test]
fn gutter_marker_uses_highest_severity_on_the_line() {
    let buffer = Buffer::new("abc\ndef\nghi");
    let mut store = Diagnostics::default();
    let mut value = batch(1, 3, 1, 0);
    value.diagnostics[0].range.end = Position {
        line: 2,
        character: 0,
    };
    store.receive(value, 0, 0, &buffer, Encoding::Utf16);
    assert_eq!(
        gutter_marker(&store.entries, &buffer, 1),
        Some(Severity::Info)
    );
    assert_eq!(gutter_marker(&store.entries, &buffer, 2), None);
}
#[test]
fn hover_card_flips_above_when_it_would_cross_the_bottom() {
    let anchor = Rect {
        x: 120.,
        y: 270.,
        width: 30.,
        height: 20.,
    };
    assert_eq!(
        place_hover(anchor, [200., 80.], [500., 320.], 12., 4., 8.),
        [108., 186.]
    );
    let anchor = Rect { y: 50., ..anchor };
    assert_eq!(
        place_hover(anchor, [200., 80.], [500., 320.], 12., 4., 8.),
        [108., 74.]
    );
    assert_eq!(
        place_hover(
            Rect { x: 2., ..anchor },
            [200., 80.],
            [500., 320.],
            12.,
            4.,
            8.
        )[0],
        8.
    );
}
#[test]
fn hover_card_header_shows_source_and_code() {
    let t = target();
    assert_eq!(t.diagnostic.header_detail(), "typescript · 2322");
    assert_eq!(t.diagnostic.severity.label(), "Error");
    let line = "Type 'number | \"3\"' is not assignable to 'number'.";
    let pieces = message_pieces(line);
    assert_eq!(
        pieces.iter().map(|p| p.text.as_str()).collect::<String>(),
        line
    );
    assert_eq!(
        pieces
            .iter()
            .filter(|p| p.code)
            .map(|p| p.text.as_str())
            .collect::<Vec<_>>(),
        ["'number | \"3\"'", "'number'"]
    );
    assert_eq!(
        message_pieces("'string' isn't compatible with 'number'")
            .iter()
            .filter(|p| p.code)
            .map(|p| p.text.as_str())
            .collect::<Vec<_>>(),
        ["'string'", "'number'"]
    );
    assert_eq!(Severity::Error.decoration_style(), Underline::Wavy);
    assert_eq!(Severity::Warning.decoration_style(), Underline::Wavy);
    assert_eq!(Severity::Info.decoration_style(), Underline::Straight);
    assert_eq!(Severity::Hint.decoration_style(), Underline::Dotted);
}
#[test]
fn hover_waits_then_survives_card_entry_and_hides_after_leaving_both() {
    let mut hover = Hover::default();
    assert!(hover.point(Some(target()), false, 0));
    hover.tick(349, 350, 80);
    assert!(hover.visible().is_none());
    hover.tick(350, 350, 80);
    assert!(hover.visible().is_some());
    assert!(!hover.point(None, true, 360));
    hover.tick(900, 350, 80);
    assert!(hover.visible().is_some());
    assert!(hover.point(None, false, 901));
    hover.tick(980, 350, 80);
    assert!(hover.visible().is_some());
    hover.tick(981, 350, 80);
    assert!(hover.visible().is_none());
}

#[test]
fn viewport_diagnostics_visit_each_entry_once() {
    let buffer = Buffer::new(&"x\n".repeat(10_000));
    let mut diagnostic = target().diagnostic;
    diagnostic.range = 0..buffer.len_bytes();
    let mut entries = vec![diagnostic.clone()];
    for line in 0..10_000 {
        diagnostic.range = line * 2..line * 2 + 1;
        entries.push(diagnostic.clone());
    }
    ROW_VISITS.with(|visits| visits.set(0));
    let rows = visible_diagnostics(&entries, &buffer, 500..550);
    assert_eq!(rows.len(), 50);
    assert!(rows.iter().all(|row| row.len() == 2));
    assert_eq!(rows[0][0].range, 0..buffer.len_bytes());
    ROW_VISITS.with(|visits| {
        assert!(
            visits.get() <= entries.len(),
            "visited {} entries for {} diagnostics",
            visits.get(),
            entries.len()
        )
    });
}

fn json_entry() -> Diagnostic {
    Diagnostic::local(
        ServerId(u64::MAX - 1),
        0..2,
        Severity::Error,
        "json",
        None,
        "expected a string".into(),
    )
}

#[test]
fn receive_local_replaces_only_its_server_and_keeps_other_producers() {
    let mut store = Diagnostics::default();
    store.receive(batch(1, 2, 1, 3), 4, 4, &Buffer::new("abc"), Encoding::Utf8);
    let entry = json_entry();
    assert!(store.receive_local(entry.server, vec![entry.clone()], 4, 4));
    assert_eq!(store.entries.len(), 2);
    assert_eq!(store.entries[0], entry);
    assert_eq!(store.entries[1].server, ServerId(1));
    assert!(store.receive_local(entry.server, vec![entry.clone()], 5, 5));
    assert_eq!(store.entries.len(), 2);
}

#[test]
fn receive_local_drops_a_stale_version() {
    let mut store = Diagnostics::default();
    let entry = json_entry();
    assert!(!store.receive_local(entry.server, vec![entry], 4, 5));
    assert!(store.entries.is_empty());
    assert_eq!(store.revision, 0);
}

#[test]
fn an_empty_local_batch_clears_that_server() {
    let mut store = Diagnostics::default();
    let entry = json_entry();
    store.receive(batch(1, 2, 1, 3), 4, 4, &Buffer::new("abc"), Encoding::Utf8);
    store.entries = Arc::new(vec![entry.clone(), store.entries[0].clone()]);
    assert!(store.receive_local(entry.server, Vec::new(), 4, 4));
    assert_eq!(store.entries.len(), 1);
    assert_eq!(store.entries[0].server, ServerId(1));
}

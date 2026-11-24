use tempest_diff::{PatchBase, emit_single_hunk, parse_unified};

const HEADER: &[u8] = b"diff --git a/f b/f\nindex aaaaaaa..bbbbbbb 100644\n--- a/f\n+++ b/f\n";

#[test]
fn rewrites_only_the_start_for_the_other_side_in_both_directions() {
    let body = b"@@ -1 +1,3 @@ first\n context\n+extra1\n+extra2\n@@ -7,2 +9,2 @@ middle\n-old\r\n+new\xff\r\n context\n@@ -17 +19 @@ last\n-old\n+new\n";
    let file = &parse_unified(&[HEADER, body].concat()).unwrap()[0];
    assert_eq!(file.hunks.len(), 3);
    let middle = &file.hunks[1];
    assert_eq!((middle.old_start, middle.new_start), (7, 9));

    for (base, expected_start) in [(PatchBase::Old, 7), (PatchBase::New, 9)] {
        let patch = emit_single_hunk(file, 1, base).unwrap();
        let files = parse_unified(&patch).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].header, HEADER);
        let mut expected = middle.clone();
        expected.old_start = expected_start;
        expected.new_start = expected_start;
        assert_eq!(files[0].hunks, [expected]);
    }
    assert!(emit_single_hunk(file, 3, PatchBase::Old).is_none());
}

#[test]
fn adjusts_the_anchor_for_empty_ranges() {
    let insertion = b"@@ -5,0 +8,2 @@\n+one\n+two\n";
    let deletion = b"@@ -8,2 +5,0 @@\n-one\n-two\n";
    for (body, base, old_start, new_start) in [
        (insertion, PatchBase::Old, 5, 6),
        (insertion, PatchBase::New, 7, 8),
        (deletion, PatchBase::Old, 8, 7),
        (deletion, PatchBase::New, 6, 5),
        (b"@@ -0,0 +1,2 @@\n+one\n+two\n", PatchBase::Old, 0, 1),
        (b"@@ -1,2 +0,0 @@\n-one\n-two\n", PatchBase::New, 1, 0),
    ] {
        let file = &parse_unified(&[HEADER, body.as_slice()].concat()).unwrap()[0];
        let patch = emit_single_hunk(file, 0, base).unwrap();
        let mut expected = file.hunks[0].clone();
        expected.old_start = old_start;
        expected.new_start = new_start;
        assert_eq!(parse_unified(&patch).unwrap()[0].hunks, [expected]);
    }
}

#[test]
fn restores_the_no_newline_markers_on_both_sides() {
    let body = b"@@ -1,1 +1,1 @@\n-old\r\n\\ No newline at end of file\n+new\xff\n\\ No newline at end of file\n";
    let input = [HEADER, body].concat();
    let file = &parse_unified(&input).unwrap()[0];
    for base in [PatchBase::Old, PatchBase::New] {
        let patch = emit_single_hunk(file, 0, base).unwrap();
        assert_eq!(patch, input);
        assert_eq!(&parse_unified(&patch).unwrap()[0], file);
    }
}

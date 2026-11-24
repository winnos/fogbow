use tempest_diff::{FileChange, LineKind, parse_unified};

#[test]
fn parses_modified_files_and_keeps_each_file_header() {
    let input = b"diff --git a/f b/f\nindex aaaaaaa..bbbbbbb 100644\n--- a/f\n+++ b/f\n@@ -9,2 +9,2 @@ function\n \n-old\r\n+new\xff\r\ndiff --git a/g b/g\n--- a/g\n+++ b/g\n@@ -1 +1 @@\n-x\n+y\n";
    let files = parse_unified(input).unwrap();
    assert_eq!(files.len(), 2);
    let first = &files[0];
    assert_eq!(first.old_path.as_deref(), Some(b"f".as_slice()));
    assert_eq!(first.new_path.as_deref(), Some(b"f".as_slice()));
    assert_eq!(first.change, FileChange::Modified);
    assert!(!first.binary);
    assert!(!first.mode_changed);
    assert_eq!(
        first.header,
        b"diff --git a/f b/f\nindex aaaaaaa..bbbbbbb 100644\n--- a/f\n+++ b/f\n"
    );
    let hunk = &first.hunks[0];
    assert_eq!(
        (
            hunk.old_start,
            hunk.old_lines,
            hunk.new_start,
            hunk.new_lines
        ),
        (9, 2, 9, 2)
    );
    assert_eq!(hunk.section, b" function");
    assert_eq!(hunk.lines[0].kind, LineKind::Context);
    assert_eq!(hunk.lines[0].content, b"\n");
    assert_eq!(hunk.lines[1].kind, LineKind::Removed);
    assert_eq!(hunk.lines[1].content, b"old\r\n");
    assert_eq!(hunk.lines[2].kind, LineKind::Added);
    assert_eq!(hunk.lines[2].content, b"new\xff\r\n");
    assert_eq!(files[1].new_path.as_deref(), Some(b"g".as_slice()));
    assert_eq!(files[1].hunks[0].new_lines, 1);
}

#[test]
fn parses_addition_and_deletion_with_dev_null() {
    let input = b"diff --git a/new b/new\nnew file mode 100644\n--- /dev/null\n+++ b/new\n@@ -0,0 +1 @@\n+text\ndiff --git a/old b/old\ndeleted file mode 100644\n--- a/old\n+++ /dev/null\n@@ -1 +0,0 @@\n-text\n";
    let files = parse_unified(input).unwrap();
    assert_eq!(files[0].change, FileChange::Added);
    assert_eq!(files[0].old_path, None);
    assert_eq!(files[0].new_path.as_deref(), Some(b"new".as_slice()));
    assert_eq!(files[0].hunks[0].old_start, 0);
    assert_eq!(files[1].change, FileChange::Deleted);
    assert_eq!(files[1].old_path.as_deref(), Some(b"old".as_slice()));
    assert_eq!(files[1].new_path, None);
    assert_eq!(files[1].hunks[0].new_lines, 0);
}

#[test]
fn parses_rename_with_and_without_edit_markers() {
    let input = b"diff --git a/a/old b/b/new\nsimilarity index 75%\nrename from a/old\nrename to b/new\n--- a/a/old\n+++ b/b/new\n@@ -1,2 +1,2 @@\n-old\n+new\n same\n";
    let files = parse_unified(input).unwrap();
    assert_eq!(files[0].change, FileChange::Renamed);
    assert_eq!(files[0].old_path.as_deref(), Some(b"a/old".as_slice()));
    assert_eq!(files[0].new_path.as_deref(), Some(b"b/new".as_slice()));
    assert_eq!(files[0].hunks.len(), 1);
    let pure_rename =
        b"diff --git a/a/old b/b/new\nsimilarity index 100%\nrename from a/old\nrename to b/new\n";
    let file = &parse_unified(pure_rename).unwrap()[0];
    assert_eq!(file.old_path, files[0].old_path);
    assert_eq!(file.new_path, files[0].new_path);
    assert_eq!(file.change, FileChange::Renamed);
    assert!(file.hunks.is_empty());
}

#[test]
fn parses_mode_only_and_empty_addition_without_path_markers() {
    let input = b"diff --git a/path b/with space b/path b/with space\nold mode 100644\nnew mode 100755\ndiff --git a/empty b/empty\nnew file mode 100644\nindex 0000000..e69de29\n";
    let files = parse_unified(input).unwrap();
    let mode = &files[0];
    assert_eq!(
        mode.old_path.as_deref(),
        Some(b"path b/with space".as_slice())
    );
    assert_eq!(mode.new_path, mode.old_path);
    assert_eq!(mode.change, FileChange::ModeOnly);
    assert!(mode.mode_changed);
    assert!(mode.hunks.is_empty());
    assert_eq!(files[1].change, FileChange::Added);
    assert_eq!(files[1].old_path, None);
    assert_eq!(files[1].new_path.as_deref(), Some(b"empty".as_slice()));
    assert!(files[1].hunks.is_empty());
}

#[test]
fn parses_both_binary_formats_and_continues_to_the_next_file() {
    let patch = b"diff --git a/image b/image\nindex 12..34 100644\nGIT binary patch\nliteral 3\nKcmZQzW&*M%+5BUc\n\n";
    let notice = b"diff --git a/old b/old\ndeleted file mode 100644\nBinary files a/old and /dev/null differ\n";
    let input = [patch.as_slice(), notice.as_slice()].concat();
    let files = parse_unified(&input).unwrap();
    assert_eq!(files.len(), 2);
    assert!(
        files
            .iter()
            .all(|file| file.binary && file.hunks.is_empty())
    );
    assert_eq!(files[0].header, patch);
    assert_eq!(files[0].change, FileChange::Modified);
    assert_eq!(files[1].change, FileChange::Deleted);
    assert_eq!(files[1].old_path.as_deref(), Some(b"old".as_slice()));
    assert_eq!(files[1].new_path, None);
}

#[test]
fn attaches_each_no_newline_marker_to_the_preceding_line() {
    let input = b"diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1 +1 @@\n-old\r\n\\ No newline at end of file\n+new\n\\ No newline at end of file\n";
    let files = parse_unified(input).unwrap();
    let lines = &files[0].hunks[0].lines;
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0].content, b"old\r");
    assert_eq!(lines[1].content, b"new");
    assert!(lines.iter().all(|line| line.no_newline));
}

#[test]
fn parses_marker_paths_with_spaces_and_c_quote_escapes() {
    for (markers, path) in [
        (
            b"--- a/space here\t\n+++ b/space here\t\n".as_slice(),
            b"space here".as_slice(),
        ),
        (
            b"--- \"a/tab\\tquote\\\"\\\\slash\"\n+++ \"b/tab\\tquote\\\"\\\\slash\"\n".as_slice(),
            b"tab\tquote\"\\slash".as_slice(),
        ),
        (
            b"--- \"a/caf\\303\\251\\nraw\\377\"\n+++ \"b/caf\\303\\251\\nraw\\377\"\n".as_slice(),
            b"caf\xc3\xa9\nraw\xff".as_slice(),
        ),
    ] {
        let input = [
            b"diff --git a/f b/f\n".as_slice(),
            markers,
            b"@@ -1 +1 @@\n-old\n+new\n",
        ]
        .concat();
        let files = parse_unified(&input).unwrap();
        assert_eq!(files[0].old_path.as_deref(), Some(path));
        assert_eq!(files[0].new_path.as_deref(), Some(path));
    }

    let quoted_mode = b"diff --git \"a/tab\\t\" \"b/tab\\t\"\nold mode 100644\nnew mode 100755\n";
    let files = parse_unified(quoted_mode).unwrap();
    assert_eq!(files[0].new_path.as_deref(), Some(b"tab\t".as_slice()));
}

#[test]
fn rejects_truncated_and_overlong_hunks_at_the_problem_line() {
    let header = b"diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1 +1 @@\n";
    for (body, line) in [
        (b"-old\n".as_slice(), 6),
        (b"-old\n-old2\n+new\n".as_slice(), 6),
        (b"-old\n+new\n+extra\n".as_slice(), 7),
        (
            b"-old\n+new\ndiff --git a/g b/g\n@@ -2 +2 @@\n-x\n".as_slice(),
            10,
        ),
    ] {
        let input = [header.as_slice(), body].concat();
        let error = parse_unified(&input).unwrap_err();
        assert_eq!(error.line, line);
        assert!(
            error
                .to_string()
                .starts_with(&format!("unified diff line {line}:"))
        );
    }
}

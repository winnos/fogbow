mod support;

use std::{
    fs,
    path::Path,
    sync::{Mutex, atomic::AtomicBool},
};

use support::TestDirectory;
use tempest_project::{
    FileMatches, FileSelection, ReplaceOutcome, ReplaceRequest, SearchError, SearchRequest,
    replace_in_files, search_project,
};
use tempest_text::SearchOptions;

fn request(root: &Path, pattern: &str, replacement: Option<&str>, regex: bool) -> SearchRequest {
    SearchRequest {
        root: root.to_owned(),
        pattern: pattern.to_owned(),
        options: SearchOptions {
            regex,
            ..SearchOptions::default()
        },
        include: vec![],
        exclude: vec![],
        include_node_modules: false,
        replace_with: replacement.map(str::to_owned),
    }
}

fn preview(request: &SearchRequest) -> Result<Vec<FileMatches>, SearchError> {
    let events = Mutex::new(Vec::new());
    search_project(request, &AtomicBool::new(false), &|event| {
        events.lock().unwrap().push(event);
    })?;
    let mut events = events.into_inner().unwrap();
    events.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(events)
}

#[test]
fn literal_template_is_used_verbatim() {
    let dir = TestDirectory::new();
    fs::write(dir.0.join("source.txt"), "needle").unwrap();
    let events = preview(&request(&dir.0, "needle", Some("$1"), false)).unwrap();
    assert_eq!(events[0].matches[0].replacement.as_deref(), Some("$1"));
    assert!(!events[0].matches[0].replacement_truncated);
}

#[test]
fn regex_template_expands_numbered_and_named_groups() {
    let dir = TestDirectory::new();
    fs::write(dir.0.join("source.txt"), "left-right").unwrap();
    let events = preview(&request(
        &dir.0,
        r"(left)-(?P<name>right)",
        Some("${name}:$1:$$"),
        true,
    ))
    .unwrap();
    assert_eq!(
        events[0].matches[0].replacement.as_deref(),
        Some("right:left:$")
    );
}

#[test]
fn preview_without_a_template_has_no_replacement() {
    let dir = TestDirectory::new();
    fs::write(dir.0.join("source.txt"), "needle").unwrap();
    let events = preview(&request(&dir.0, "needle", None, false)).unwrap();
    assert_eq!(events[0].matches[0].replacement, None);
    assert!(!events[0].matches[0].replacement_truncated);
}

#[test]
fn unknown_group_in_the_template_is_a_template_error() {
    let dir = TestDirectory::new();
    let result = preview(&request(&dir.0, "(needle)", Some("${missing}"), true));
    assert!(
        matches!(result, Err(SearchError::Template(error)) if error.message.contains("missing"))
    );
}

#[test]
fn preview_does_not_touch_the_file() {
    let dir = TestDirectory::new();
    let path = dir.0.join("source.txt");
    fs::write(&path, "needle\r\n").unwrap();
    let original_mtime = fs::metadata(&path).unwrap().modified().unwrap();
    let events = preview(&request(&dir.0, "needle", Some("replacement"), false)).unwrap();
    assert_eq!(
        events[0].matches[0].replacement.as_deref(),
        Some("replacement")
    );
    assert_eq!(fs::read(&path).unwrap(), b"needle\r\n");
    assert_eq!(
        fs::metadata(&path).unwrap().modified().unwrap(),
        original_mtime
    );
}

#[test]
fn fingerprint_differs_after_a_same_length_edit() {
    let dir = TestDirectory::new();
    let path = dir.0.join("source.txt");
    fs::write(&path, "one needle").unwrap();
    let query = request(&dir.0, "needle", None, false);
    let before = preview(&query).unwrap()[0].fingerprint;
    fs::write(&path, "two needle").unwrap();
    let after = preview(&query).unwrap()[0].fingerprint;
    assert_ne!(before, after);
}

#[test]
fn long_replacement_is_bounded_and_flagged() {
    let dir = TestDirectory::new();
    let text = "ệ".repeat(1024 * 1024 / "ệ".len());
    fs::write(dir.0.join("source.txt"), &text).unwrap();
    let events = preview(&request(&dir.0, ".+", Some("$0$0"), true)).unwrap();
    let m = &events[0].matches[0];
    let replacement = m.replacement.as_ref().unwrap();
    assert_eq!(replacement.len(), 255);
    assert!(replacement.capacity() <= 256);
    assert!(text.starts_with(replacement));
    assert!(m.replacement_truncated);
}

fn selection(file: &FileMatches, matches: &[usize]) -> FileSelection {
    FileSelection {
        path: file.path.clone(),
        fingerprint: file.fingerprint,
        ranges: matches
            .iter()
            .map(|&i| file.matches[i].range.clone())
            .collect(),
    }
}

fn application(query: &SearchRequest, files: Vec<FileSelection>) -> ReplaceRequest {
    ReplaceRequest {
        root: query.root.clone(),
        pattern: query.pattern.clone(),
        options: query.options,
        replace_with: query.replace_with.clone().unwrap(),
        files,
    }
}

#[test]
fn selected_matches_are_replaced_and_the_others_are_left() {
    let dir = TestDirectory::new();
    let path = dir.0.join("source.txt");
    fs::write(&path, "needle needle needle").unwrap();
    let query = request(&dir.0, "needle", Some("new"), false);
    let events = preview(&query).unwrap();
    let results =
        replace_in_files(&application(&query, vec![selection(&events[0], &[0, 2])])).unwrap();
    assert_eq!(fs::read_to_string(path).unwrap(), "new needle new");
    assert_eq!(results[0].outcome, ReplaceOutcome::Applied { count: 2 });
}

#[test]
fn only_selected_files_are_written() {
    let dir = TestDirectory::new();
    let selected = dir.0.join("a.txt");
    let other = dir.0.join("b.txt");
    fs::write(&selected, "needle").unwrap();
    fs::write(&other, "needle").unwrap();
    let mtime = fs::metadata(&other).unwrap().modified().unwrap();
    let query = request(&dir.0, "needle", Some("new"), false);
    let events = preview(&query).unwrap();
    let results =
        replace_in_files(&application(&query, vec![selection(&events[0], &[0])])).unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(fs::read_to_string(&other).unwrap(), "needle");
    assert_eq!(fs::metadata(&other).unwrap().modified().unwrap(), mtime);
    assert_eq!(fs::read_to_string(selected).unwrap(), "new");
}

#[test]
fn file_changed_since_the_search_is_refused_and_untouched() {
    let dir = TestDirectory::new();
    let path = dir.0.join("source.txt");
    fs::write(&path, "needle A").unwrap();
    let query = request(&dir.0, "needle", Some("new"), false);
    let events = preview(&query).unwrap();
    fs::write(&path, "needle B").unwrap();
    let results =
        replace_in_files(&application(&query, vec![selection(&events[0], &[0])])).unwrap();
    assert_eq!(results[0].outcome, ReplaceOutcome::Stale);
    assert_eq!(fs::read_to_string(path).unwrap(), "needle B");
}

#[test]
fn deleted_file_is_reported_and_other_files_still_apply() {
    let dir = TestDirectory::new();
    let removed = dir.0.join("a.txt");
    let remaining = dir.0.join("b.txt");
    fs::write(&removed, "needle").unwrap();
    fs::write(&remaining, "needle").unwrap();
    let query = request(&dir.0, "needle", Some("new"), false);
    let events = preview(&query).unwrap();
    fs::remove_file(&removed).unwrap();
    let files = events.iter().map(|file| selection(file, &[0])).collect();
    let results = replace_in_files(&application(&query, files)).unwrap();
    assert_eq!(results.len(), 2);
    assert_eq!(results[0].path, Path::new("a.txt"));
    assert!(matches!(results[0].outcome, ReplaceOutcome::Failed(_)));
    assert!(!removed.exists());
    assert_eq!(results[1].path, Path::new("b.txt"));
    assert_eq!(results[1].outcome, ReplaceOutcome::Applied { count: 1 });
    assert_eq!(fs::read_to_string(remaining).unwrap(), "new");
}

#[test]
fn mixed_line_endings_outside_the_edits_are_byte_identical() {
    let dir = TestDirectory::new();
    let path = dir.0.join("mixed.txt");
    fs::write(&path, b"first\r\nneedle\r\nmid\nonly\rlone\r\nneedle\n").unwrap();
    let query = request(&dir.0, "needle", Some("new"), false);
    let events = preview(&query).unwrap();
    let results =
        replace_in_files(&application(&query, vec![selection(&events[0], &[1])])).unwrap();
    assert_eq!(results[0].outcome, ReplaceOutcome::Applied { count: 1 });
    assert_eq!(
        fs::read(path).unwrap(),
        b"first\r\nneedle\r\nmid\nonly\rlone\r\nnew\n"
    );
}

fn fixture(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/ts-sample")
        .join(name)
}

#[test]
fn replacement_newlines_use_the_file_style() {
    let dir = TestDirectory::new();
    let path = dir.0.join("crlf.ts");
    fs::copy(fixture("crlf.ts"), &path).unwrap();
    let query = request(
        &dir.0,
        "const first = 1;",
        Some("const first = 2;\n// inserted"),
        false,
    );
    let events = preview(&query).unwrap();
    let results =
        replace_in_files(&application(&query, vec![selection(&events[0], &[0])])).unwrap();
    assert_eq!(results[0].outcome, ReplaceOutcome::Applied { count: 1 });
    assert_eq!(
        fs::read(path).unwrap(),
        b"export const first = 2;\r\n// inserted\r\nexport const second = 2;\r\n"
    );
}

#[test]
fn regex_groups_are_expanded_from_the_fresh_text() {
    let dir = TestDirectory::new();
    let path = dir.0.join("source.txt");
    fs::write(&path, "left-right").unwrap();
    let query = request(&dir.0, r"(left)-(?P<name>right)", Some("$1"), true);
    let events = preview(&query).unwrap();
    assert_eq!(events[0].matches[0].replacement.as_deref(), Some("left"));
    let mut apply = application(&query, vec![selection(&events[0], &[0])]);
    apply.replace_with = "${name}:$1".into();
    let results = replace_in_files(&apply).unwrap();
    assert_eq!(results[0].outcome, ReplaceOutcome::Applied { count: 1 });
    assert_eq!(fs::read_to_string(path).unwrap(), "right:left");
}

#[test]
fn invalid_utf8_file_is_read_only() {
    let dir = TestDirectory::new();
    let path = dir.0.join("bad-utf8.ts");
    let original = fs::read(fixture("bad-utf8.ts")).unwrap();
    fs::write(&path, &original).unwrap();
    let query = request(&dir.0, "const", Some("let"), false);
    let events = preview(&query).unwrap();
    assert!(events[0].read_only);
    let results =
        replace_in_files(&application(&query, vec![selection(&events[0], &[0])])).unwrap();
    assert_eq!(results[0].outcome, ReplaceOutcome::ReadOnly);
    assert_eq!(fs::read(path).unwrap(), original);
}

#[cfg(unix)]
#[test]
fn permissions_and_symlink_target_survive_the_write() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dir = TestDirectory::new();
    let outside = TestDirectory::new();
    let internal = dir.0.join("internal.txt");
    let external = outside.0.join("external.txt");
    fs::write(&internal, "needle").unwrap();
    fs::write(&external, "needle").unwrap();
    fs::set_permissions(&internal, fs::Permissions::from_mode(0o640)).unwrap();
    let query = request(&dir.0, "needle", Some("new"), false);
    let events = preview(&query).unwrap();
    let mut kept = selection(&events[0], &[0]);
    kept.path = "inside-link.txt".into();
    symlink(&internal, dir.0.join(&kept.path)).unwrap();
    let mut refused = selection(&events[0], &[0]);
    refused.path = "outside-link.txt".into();
    symlink(&external, dir.0.join(&refused.path)).unwrap();
    let results = replace_in_files(&application(&query, vec![kept, refused])).unwrap();
    assert_eq!(results[0].outcome, ReplaceOutcome::Applied { count: 1 });
    assert!(dir.0.join("inside-link.txt").is_symlink());
    assert_eq!(fs::read_to_string(&internal).unwrap(), "new");
    assert_eq!(
        fs::metadata(internal).unwrap().permissions().mode() & 0o777,
        0o640
    );
    assert!(matches!(results[1].outcome, ReplaceOutcome::Failed(_)));
    assert_eq!(fs::read_to_string(external).unwrap(), "needle");
}

#[test]
fn path_escaping_the_root_is_refused() {
    let dir = TestDirectory::new();
    let root = dir.0.join("root");
    let outside = dir.0.join("outside.txt");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("inside.txt"), "needle").unwrap();
    fs::write(&outside, "needle").unwrap();
    let query = request(&root, "needle", Some("new"), false);
    let events = preview(&query).unwrap();
    let mut relative = selection(&events[0], &[0]);
    relative.path = "../outside.txt".into();
    let mut absolute = selection(&events[0], &[0]);
    absolute.path = outside.clone();
    let results = replace_in_files(&application(&query, vec![relative, absolute])).unwrap();
    assert!(
        results
            .iter()
            .all(|result| matches!(result.outcome, ReplaceOutcome::Failed(_)))
    );
    assert_eq!(fs::read_to_string(outside).unwrap(), "needle");
}

#[test]
fn regex_capture_swap_across_a_crlf_line_break_keeps_crlf() {
    let dir = TestDirectory::new();
    let path = dir.0.join("crlf.txt");
    fs::write(&path, b"head\r\nleft\r\nright\r\ntail\r\n").unwrap();
    let query = request(&dir.0, r"(?P<a>left)\n(right)", Some("$2\n${a}"), true);
    let events = preview(&query).unwrap();
    assert_eq!(
        events[0].matches[0].replacement.as_deref(),
        Some("right\nleft")
    );
    let results =
        replace_in_files(&application(&query, vec![selection(&events[0], &[0])])).unwrap();
    assert_eq!(results[0].outcome, ReplaceOutcome::Applied { count: 1 });
    assert_eq!(
        fs::read(path).unwrap(),
        b"head\r\nright\r\nleft\r\ntail\r\n"
    );
}

#[test]
fn selected_range_that_is_not_a_current_match_is_stale_and_untouched() {
    let dir = TestDirectory::new();
    let path = dir.0.join("source.txt");
    fs::write(&path, "needle needle").unwrap();
    let query = request(&dir.0, "needle", Some("new"), false);
    let events = preview(&query).unwrap();
    let mut shifted = selection(&events[0], &[0, 1]);
    shifted.ranges[1] = 1..7;
    let results = replace_in_files(&application(&query, vec![shifted])).unwrap();
    assert_eq!(results[0].outcome, ReplaceOutcome::Stale);
    assert_eq!(fs::read_to_string(path).unwrap(), "needle needle");
}

#[cfg(unix)]
#[test]
fn symlinked_directory_escaping_the_root_is_refused() {
    let dir = TestDirectory::new();
    let outside = TestDirectory::new();
    fs::write(dir.0.join("inside.txt"), "needle").unwrap();
    fs::write(outside.0.join("victim.txt"), "needle").unwrap();
    let query = request(&dir.0, "needle", Some("new"), false);
    let events = preview(&query).unwrap();
    std::os::unix::fs::symlink(&outside.0, dir.0.join("linked")).unwrap();
    let mut escaping = selection(&events[0], &[0]);
    escaping.path = "linked/victim.txt".into();
    let results = replace_in_files(&application(&query, vec![escaping])).unwrap();
    assert!(matches!(results[0].outcome, ReplaceOutcome::Failed(_)));
    assert_eq!(
        fs::read_to_string(outside.0.join("victim.txt")).unwrap(),
        "needle"
    );
}

#[test]
fn a_fingerprint_matches_only_the_bytes_it_was_taken_from() {
    let dir = TestDirectory::new();
    let original = b"needle\r\n";
    fs::write(dir.0.join("source.txt"), original).unwrap();
    let events = preview(&request(&dir.0, "needle", Some("new"), false)).unwrap();
    let fingerprint = events[0].fingerprint;
    assert!(fingerprint.matches(original));
    assert!(!fingerprint.matches(b"Needle\r\n"));
    assert!(!fingerprint.matches(b"needle\n"));
}

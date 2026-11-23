mod support;

use std::{
    fs,
    path::Path,
    sync::{Mutex, atomic::AtomicBool},
};

use support::TestDirectory;
use tempest_project::{FileMatches, SearchError, SearchRequest, search_project};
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

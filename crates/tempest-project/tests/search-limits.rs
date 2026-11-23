mod support;

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, atomic::AtomicBool},
    time::Instant,
};

use support::TestDirectory;
use tempest_project::{FileMatches, SearchRequest, SearchSummary, search_project};
use tempest_text::SearchOptions;

fn request(root: impl AsRef<Path>, pattern: &str) -> SearchRequest {
    SearchRequest {
        root: root.as_ref().to_owned(),
        pattern: pattern.into(),
        options: SearchOptions::default(),
        include: vec![],
        exclude: vec![],
        include_node_modules: false,
        replace_with: None,
    }
}

fn run(request: &SearchRequest) -> (Vec<FileMatches>, SearchSummary) {
    let events = Mutex::new(Vec::new());
    let summary = search_project(request, &AtomicBool::new(false), &|event| {
        events.lock().unwrap().push(event);
    })
    .unwrap();
    let mut events = events.into_inner().unwrap();
    events.sort_by(|a, b| a.path.cmp(&b.path));
    (events, summary)
}

#[test]
fn file_with_a_nul_byte_in_the_first_block_is_skipped_as_binary() {
    let dir = TestDirectory::new();
    let mut binary = vec![b'x'; 8191];
    binary.extend(b"\0needle");
    fs::write(dir.0.join("binary.txt"), &binary).unwrap();
    binary.insert(0, b'x');
    fs::write(dir.0.join("text.txt"), binary).unwrap();
    let (events, summary) = run(&request(&dir.0, "needle"));
    assert_eq!(summary.skipped_binary, 1);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].path, Path::new("text.txt"));
}

#[test]
fn preview_is_bounded_and_cut_on_char_boundaries() {
    let dir = TestDirectory::new();
    let text = "ệ".repeat(1024 * 1024 / "ệ".len());
    fs::write(dir.0.join("long.txt"), &text).unwrap();
    let mut query = request(&dir.0, ".+");
    query.options.regex = true;
    let (events, _) = run(&query);
    let m = &events[0].matches[0];
    assert_eq!(m.range, 0..text.len());
    assert_eq!(m.preview.len(), 255);
    assert_eq!(m.matched.len(), 255);
    assert!(m.truncated);
    assert!(m.matched.starts_with(&m.preview[m.preview_match.clone()]));
    assert!(text.starts_with(&m.matched));
}

fn prepared_fixture() -> PathBuf {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ts-sample");
    assert!(
        fixture.join("perf/huge.js").is_file() && fixture.join("stress").is_dir(),
        "Run fixtures/ts-sample/prepare.sh (project-local install) first"
    );
    fixture
}

#[test]
fn prepared_fixture_search_stays_within_limits() {
    let mut query = request(prepared_fixture(), "value");
    query.include = ["stress/**", "perf/min.js", "perf/huge.js"]
        .map(String::from)
        .into();
    let start = Instant::now();
    let (events, summary) = run(&query);
    let elapsed = start.elapsed();
    assert_eq!(
        events
            .iter()
            .filter(|event| event.path.starts_with("stress"))
            .count(),
        5000
    );
    assert!(summary.skipped_too_large >= 1);
    let minified = events
        .iter()
        .find(|event| event.path == Path::new("perf/min.js"))
        .unwrap();
    assert!(minified.matches.iter().all(|m| m.preview.len() <= 256));
    println!(
        "stress/files: 5000, matches: {}, search wall: {:.3}s",
        summary.matches,
        elapsed.as_secs_f64()
    );
}

#[test]
fn prepared_fixture_perf_search_stops_at_match_cap() {
    let mut query = request(prepared_fixture(), "e");
    query.include.push("perf/**".into());
    let start = Instant::now();
    let (events, summary) = run(&query);
    let elapsed = start.elapsed();
    assert!(summary.capped);
    assert_eq!(summary.matches, 20_000);
    assert_eq!(
        summary.matches,
        events
            .iter()
            .map(|event| event.matches.len())
            .sum::<usize>()
    );
    assert!(events.iter().all(|event| event.path.starts_with("perf")));
    println!(
        "perf/capped: {}, matches: {}, search wall: {:.3}s",
        summary.capped,
        summary.matches,
        elapsed.as_secs_f64()
    );
}

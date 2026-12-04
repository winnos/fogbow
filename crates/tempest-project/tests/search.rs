mod support;

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, atomic::AtomicBool},
};

use support::TestDirectory;
use tempest_project::{
    FileMatches, FileSelection, ReplaceOutcome, ReplaceRequest, SearchError, SearchRequest,
    SearchSummary, open_file, replace_in_files, search_project, search_project_with_overlay,
    search_project_within,
};
use tempest_text::{Buffer, SearchOptions, SearchQuery};

fn request(root: &Path, pattern: &str) -> SearchRequest {
    SearchRequest {
        root: root.to_owned(),
        pattern: pattern.to_owned(),
        options: SearchOptions::default(),
        include: Vec::new(),
        exclude: Vec::new(),
        include_node_modules: false,
        replace_with: None,
    }
}

fn write(root: &Path, path: &str, text: impl AsRef<[u8]>) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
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

fn run_overlay(
    request: &SearchRequest,
    overlay: impl Fn(&Path) -> Option<Buffer> + Sync,
) -> (Vec<FileMatches>, SearchSummary) {
    let events = Mutex::new(Vec::new());
    let summary =
        search_project_with_overlay(request, &overlay, &AtomicBool::new(false), &|event| {
            events.lock().unwrap().push(event);
        })
        .unwrap();
    let mut events = events.into_inner().unwrap();
    events.sort_by(|a, b| a.path.cmp(&b.path));
    (events, summary)
}

fn paths(events: &[FileMatches]) -> Vec<&Path> {
    events.iter().map(|event| event.path.as_path()).collect()
}

fn run_filtered(
    request: &SearchRequest,
    directory: Option<&Path>,
    filter: impl Fn(&Path) -> bool + Sync,
) -> (Vec<FileMatches>, SearchSummary) {
    let events = Mutex::new(Vec::new());
    let summary = search_project_within(
        request,
        directory,
        &filter,
        &|_| None,
        &AtomicBool::new(false),
        &|event| events.lock().unwrap().push(event),
    )
    .unwrap();
    let mut events = events.into_inner().unwrap();
    events.sort_by(|a, b| a.path.cmp(&b.path));
    (events, summary)
}

#[test]
fn a_path_filter_keeps_only_matching_files() {
    let dir = TestDirectory::new();
    write(&dir.0, "src/keep.ts", "needle");
    write(&dir.0, "lib/drop.ts", "needle");
    let (events, summary) = run_filtered(&request(&dir.0, "needle"), None, |path| {
        path.starts_with("src")
    });
    assert_eq!(paths(&events), [Path::new("src/keep.ts")]);
    assert_eq!(summary.files_searched, 1);
}

#[test]
fn a_filtered_out_binary_file_is_not_counted_as_skipped() {
    let dir = TestDirectory::new();
    write(&dir.0, "binary.ts", b"\0needle");
    let query = request(&dir.0, "needle");
    assert_eq!(run(&query).1.skipped_binary, 1);
    let (events, summary) = run_filtered(&query, None, |_| false);
    assert!(events.is_empty());
    assert_eq!(summary.skipped_binary, 0);
}

#[test]
fn a_path_filter_combines_with_includes_and_the_directory() {
    let dir = TestDirectory::new();
    for path in ["src/keep.ts", "src/drop.ts", "src/keep.js", "lib/keep.ts"] {
        write(&dir.0, path, "needle");
    }
    let mut query = request(&dir.0, "needle");
    query.include.push("*.ts".into());
    let asked = Mutex::new(Vec::new());
    let (events, _) = run_filtered(&query, Some(Path::new("src")), |path| {
        asked.lock().unwrap().push(path.to_owned());
        path.file_stem().unwrap() == "keep"
    });
    assert_eq!(paths(&events), [Path::new("src/keep.ts")]);
    let mut asked = asked.into_inner().unwrap();
    asked.sort();
    assert_eq!(asked, ["src/drop.ts", "src/keep.ts"].map(PathBuf::from));
}

#[test]
fn a_path_filter_cannot_unignore_a_gitignored_file() {
    let dir = TestDirectory::new();
    write(&dir.0, ".gitignore", "ignored.ts\n");
    write(&dir.0, "ignored.ts", "needle");
    write(&dir.0, "visible.ts", "needle");
    let (events, _) = run_filtered(&request(&dir.0, "needle"), None, |path| {
        path != Path::new(".gitignore")
    });
    assert_eq!(paths(&events), [Path::new("visible.ts")]);
}

#[cfg(unix)]
#[test]
fn a_path_filter_sees_root_relative_paths_under_a_symlinked_root() {
    let dir = TestDirectory::new();
    write(&dir.0, "project/src/keep.ts", "needle");
    let link_parent = TestDirectory::new();
    let link = link_parent.0.join("alias");
    std::os::unix::fs::symlink(&dir.0, &link).unwrap();
    let root = link.join("project");
    assert_ne!(root, root.canonicalize().unwrap());
    let (events, _) = run_filtered(&request(&root, "needle"), None, |path| {
        path == Path::new("src/keep.ts")
    });
    assert_eq!(paths(&events), [Path::new("src/keep.ts")]);
}

#[test]
fn literal_search_reports_path_line_column_and_line_text() {
    let dir = TestDirectory::new();
    let prefix = "Tiếng Việt ";
    write(
        &dir.0,
        "src/some file.ts",
        format!("first\n{prefix}needle!\nlast\n"),
    );
    let (events, _) = run(&request(&dir.0, "needle"));
    assert_eq!(paths(&events), [Path::new("src/some file.ts")]);
    let [m] = events[0].matches.as_slice() else {
        panic!("wanted exactly one match")
    };
    let start = "first\n".len() + prefix.len();
    assert_eq!(m.range, start..start + 6);
    assert_eq!((m.line, m.column), (1, prefix.len()));
    assert_eq!(m.preview, format!("{prefix}needle!"));
    assert_eq!(m.preview_match, prefix.len()..prefix.len() + 6);
    assert_eq!(m.matched, "needle");
}

#[test]
fn match_case_toggle_changes_the_result_set() {
    let dir = TestDirectory::new();
    write(&dir.0, "source.ts", "Foo foo");
    let mut query = request(&dir.0, "foo");
    let (events, _) = run(&query);
    assert_eq!(
        events[0]
            .matches
            .iter()
            .map(|m| m.matched.as_str())
            .collect::<Vec<_>>(),
        ["Foo", "foo"]
    );
    query.options.case_sensitive = true;
    let (events, _) = run(&query);
    assert_eq!(
        events[0]
            .matches
            .iter()
            .map(|m| m.matched.as_str())
            .collect::<Vec<_>>(),
        ["foo"]
    );
}

#[test]
fn whole_word_toggle_matches_in_editor_find() {
    let dir = TestDirectory::new();
    let text = "concat cat catfish\n";
    write(&dir.0, "source.ts", text);
    let mut query = request(&dir.0, "cat");
    for (whole_word, count) in [(false, 3), (true, 1)] {
        query.options.whole_word = whole_word;
        let expected = SearchQuery::new(&query.pattern, query.options)
            .unwrap()
            .unwrap()
            .find(&Buffer::new(text), &[], usize::MAX, &|| false)
            .unwrap();
        let (events, _) = run(&query);
        let found: Vec<_> = events[0].matches.iter().map(|m| m.range.clone()).collect();
        assert_eq!(found, expected.ranges);
        assert_eq!(found.len(), count);
    }
}

#[test]
fn regex_search_matches_across_lines_and_rejects_a_bad_pattern() {
    let dir = TestDirectory::new();
    write(&dir.0, "source.ts", "cat\ndog");
    let mut query = request(&dir.0, r"c.t\nd.g");
    query.options.regex = true;
    let (events, _) = run(&query);
    assert_eq!(events.len(), 1);
    let m = &events[0].matches[0];
    assert_eq!(m.range, 0..7);
    assert_eq!(m.matched, "cat\ndog");
    assert_eq!(m.preview, "cat");
    assert_eq!(m.preview_match, 0..3);

    query.pattern = "(".into();
    assert!(matches!(
        search_project(&query, &AtomicBool::new(false), &|_| {}),
        Err(SearchError::Pattern(_))
    ));
}

#[test]
fn gitignored_and_node_modules_files_are_skipped() {
    let dir = TestDirectory::new();
    write(&dir.0, "src/.gitignore", "generated.ts\n");
    for path in [
        "src/generated.ts",
        "src/.git/internal.ts",
        "node_modules/pkg/index.ts",
        ".hidden",
    ] {
        write(&dir.0, path, "needle");
    }
    let (events, _) = run(&request(&dir.0, "needle"));
    assert_eq!(paths(&events), [Path::new(".hidden")]);
}

#[test]
fn each_file_is_reported_once_and_the_summary_counts_agree() {
    let dir = TestDirectory::new();
    let expected: Vec<_> = (0..200)
        .map(|i| PathBuf::from(format!("dir-{:02}/file-{i:03}.txt", i / 10)))
        .collect();
    for path in &expected {
        write(&dir.0, path.to_str().unwrap(), "needle needle\n");
    }
    let (events, summary) = run(&request(&dir.0, "needle"));
    assert_eq!(
        paths(&events),
        expected.iter().map(PathBuf::as_path).collect::<Vec<_>>()
    );
    assert!(events.iter().all(|event| event.matches.len() == 2));
    assert_eq!(summary.files_searched, 200);
    assert_eq!(
        summary.matches,
        events
            .iter()
            .map(|event| event.matches.len())
            .sum::<usize>()
    );
    assert_eq!(summary.matches, 400);
}

#[test]
fn invalid_utf8_file_is_searched_and_flagged_read_only() {
    let dir = TestDirectory::new();
    write(&dir.0, "bad.txt", b"\xff needle");
    let (events, _) = run(&request(&dir.0, "needle"));
    assert_eq!(paths(&events), [Path::new("bad.txt")]);
    assert!(events[0].read_only);
    assert_eq!(events[0].matches[0].preview, "� needle");
}

#[test]
fn crlf_file_reports_normalized_offsets() {
    let dir = TestDirectory::new();
    write(&dir.0, "crlf.txt", b"first\r\nneedle\r\n");
    let query = request(&dir.0, "needle");
    let (events, _) = run(&query);
    let buffer = open_file(dir.0.join("crlf.txt")).unwrap().buffer;
    let opened = SearchQuery::new(&query.pattern, query.options)
        .unwrap()
        .unwrap()
        .find(&buffer, &[], 1, &|| false)
        .unwrap();
    assert_eq!(events[0].matches[0].range, opened.ranges[0]);
    assert_eq!(events[0].matches[0].range, 6..12);
}

#[test]
fn empty_pattern_returns_an_empty_summary() {
    let dir = TestDirectory::new();
    write(&dir.0, "source.ts", "needle");
    let (events, summary) = run(&request(&dir.0, ""));
    assert!(events.is_empty());
    assert_eq!(summary, SearchSummary::default());
}

#[cfg(unix)]
#[test]
fn missing_or_symlink_root_is_an_error() {
    let dir = TestDirectory::new();
    let missing = dir.0.join("missing");
    let symlink = dir.0.join("symlink");
    std::os::unix::fs::symlink(&dir.0, &symlink).unwrap();
    for path in [missing, symlink] {
        assert!(
            matches!(
                search_project(&request(&path, "needle"), &AtomicBool::new(false), &|_| {}),
                Err(SearchError::Root(_))
            ),
            "{path:?}"
        );
    }
}

#[cfg(unix)]
#[test]
fn symlinked_files_and_directories_are_not_followed() {
    let dir = TestDirectory::new();
    let outside = TestDirectory::new();
    write(&dir.0, "kept.txt", "needle");
    write(&outside.0, "outside.txt", "needle");
    std::os::unix::fs::symlink(&outside.0, dir.0.join("link-dir")).unwrap();
    std::os::unix::fs::symlink(outside.0.join("outside.txt"), dir.0.join("link-file.txt")).unwrap();
    let (events, _) = run(&request(&dir.0, "needle"));
    assert_eq!(paths(&events), [Path::new("kept.txt")]);
}

#[test]
fn include_glob_descends_into_directories_that_do_not_match_it() {
    let dir = TestDirectory::new();
    write(&dir.0, "a/b/c/deep.ts", "needle");
    let mut query = request(&dir.0, "needle");
    query.include.push("*.ts".into());
    let (events, _) = run(&query);
    assert_eq!(paths(&events), [Path::new("a/b/c/deep.ts")]);
}

#[test]
fn relative_root_does_not_strip_matching_child_name_from_include() {
    let root = tempfile::Builder::new()
        .prefix("app-")
        .tempdir_in(".")
        .unwrap();
    let name = root.path().file_name().unwrap().to_str().unwrap();
    let relative_root = Path::new(name);
    let child_file = format!("{name}/main.ts");
    write(relative_root, &child_file, "needle");
    let mut request = request(relative_root, "needle");
    request.include = vec![format!("{name}/**")];

    let (events, _) = run(&request);
    assert_eq!(paths(&events), [Path::new(&child_file)]);
}

#[test]
fn include_glob_filters_other_extensions() {
    let dir = TestDirectory::new();
    for path in ["a/main.ts", "a/main.js", "readme.md"] {
        write(&dir.0, path, "needle");
    }
    let mut query = request(&dir.0, "needle");
    query.include.push("*.ts".into());
    let (events, summary) = run(&query);
    assert_eq!(paths(&events), [Path::new("a/main.ts")]);
    assert_eq!(summary.files_searched, 1);
}

#[test]
fn exclude_glob_removes_matches_from_included_files() {
    let dir = TestDirectory::new();
    for path in ["src/main.ts", "src/main.spec.ts", "src/main.js"] {
        write(&dir.0, path, "needle");
    }
    let mut query = request(&dir.0, "needle");
    query.include.push("*.ts".into());
    query.exclude.push("*.spec.ts".into());
    let (events, _) = run(&query);
    assert_eq!(paths(&events), [Path::new("src/main.ts")]);
}

#[test]
fn exclude_glob_with_a_directory_pattern_skips_the_subtree() {
    let dir = TestDirectory::new();
    for path in ["dist/bundle.js", "dist/nested/chunk.js", "src/main.ts"] {
        write(&dir.0, path, "needle");
    }
    let mut query = request(&dir.0, "needle");
    query.exclude.push("dist/**".into());
    let (events, summary) = run(&query);
    assert_eq!(paths(&events), [Path::new("src/main.ts")]);
    assert_eq!(summary.files_searched, 1);
}

#[test]
fn gitignore_still_applies_when_an_include_glob_matches() {
    let dir = TestDirectory::new();
    write(&dir.0, "src/.gitignore", "generated.ts\n");
    for path in ["src/generated.ts", "src/kept.ts"] {
        write(&dir.0, path, "needle");
    }
    let mut query = request(&dir.0, "needle");
    query.include.push("*.ts".into());
    let (events, _) = run(&query);
    assert_eq!(paths(&events), [Path::new("src/kept.ts")]);
}

#[test]
fn node_modules_is_searched_only_when_requested() {
    let dir = TestDirectory::new();
    write(&dir.0, "app/file.ts", "needle");
    write(&dir.0, "app/node_modules/pkg/index.ts", "needle");
    write(&dir.0, "app/.git/file.ts", "needle");
    let mut query = request(&dir.0, "needle");
    let (events, _) = run(&query);
    assert_eq!(paths(&events), [Path::new("app/file.ts")]);
    query.include_node_modules = true;
    let (events, _) = run(&query);
    assert_eq!(
        paths(&events),
        ["app/file.ts", "app/node_modules/pkg/index.ts"].map(Path::new)
    );
}

#[test]
fn invalid_glob_is_a_glob_error_naming_the_glob() {
    let dir = TestDirectory::new();
    for include in [true, false] {
        let mut query = request(&dir.0, "needle");
        if include {
            &mut query.include
        } else {
            &mut query.exclude
        }
        .push("[bad".into());
        let result = search_project(&query, &AtomicBool::new(false), &|_| {});
        assert!(
            matches!(result, Err(SearchError::Glob { glob, message }) if glob == "[bad" && !message.is_empty())
        );
    }
}

#[test]
fn cancelling_before_the_search_delivers_nothing() {
    let dir = TestDirectory::new();
    write(&dir.0, "match.txt", "needle");
    let summary = search_project(&request(&dir.0, "needle"), &AtomicBool::new(true), &|_| {
        panic!("cancelled search delivered a file");
    })
    .unwrap();
    assert!(summary.cancelled);
    assert_eq!(summary.matches, 0);
    assert_eq!(summary.files_searched, 0);
}

#[test]
fn cancelling_from_the_sink_stops_before_all_files_are_reported() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let dir = TestDirectory::new();
    for i in 0..2000 {
        write(&dir.0, &format!("dir-{}/file-{i}.txt", i / 100), "needle");
    }
    let cancelled = AtomicBool::new(false);
    let delivered = AtomicUsize::new(0);
    let summary = search_project(&request(&dir.0, "needle"), &cancelled, &|event| {
        delivered.fetch_add(event.matches.len(), Ordering::Relaxed);
        cancelled.store(true, Ordering::Relaxed);
    })
    .unwrap();
    let matches = delivered.into_inner();
    assert!((1..2000).contains(&matches), "delivered {matches} matches");
    assert_eq!(summary.matches, matches);
    assert!(summary.cancelled);
}

#[test]
fn nested_gitignore_negation_reincludes_a_file_the_root_ignored() {
    let dir = TestDirectory::new();
    write(&dir.0, ".gitignore", "*.gen.ts\nbuild/\n/out.ts\n");
    write(&dir.0, "src/.gitignore", "!keep.gen.ts\n");
    for path in [
        "src/keep.gen.ts",
        "src/drop.gen.ts",
        "drop.gen.ts",
        "build/a.ts",
        "src/build/b.ts",
        "out.ts",
        "src/out.ts",
    ] {
        write(&dir.0, path, "needle");
    }
    let (events, _) = run(&request(&dir.0, "needle"));
    assert_eq!(
        paths(&events),
        ["src/keep.gen.ts", "src/out.ts"].map(Path::new)
    );
}

#[test]
fn include_naming_a_gitignored_file_does_not_unignore_it() {
    let dir = TestDirectory::new();
    write(&dir.0, ".gitignore", "secret.ts\n");
    write(&dir.0, "secret.ts", "needle");
    write(&dir.0, "public.ts", "needle");
    let mut query = request(&dir.0, "needle");
    query.include = vec!["secret.ts".into(), "public.ts".into()];
    let (events, _) = run(&query);
    assert_eq!(paths(&events), [Path::new("public.ts")]);
}

#[test]
fn exclude_wins_over_an_include_naming_the_same_file() {
    let dir = TestDirectory::new();
    write(&dir.0, "a.ts", "needle");
    write(&dir.0, "b.ts", "needle");
    let mut query = request(&dir.0, "needle");
    query.include.push("*.ts".into());
    query.exclude.push("a.ts".into());
    let (events, _) = run(&query);
    assert_eq!(paths(&events), [Path::new("b.ts")]);
}

#[test]
fn whole_word_treats_vietnamese_letters_and_combining_marks_as_word_characters() {
    let dir = TestDirectory::new();
    // "ăcat" and "catđ" glue letters to the word; "cafe\u{301}" is "café" in NFD.
    write(
        &dir.0,
        "source.ts",
        "ăcat catđ (cat) cafe\u{301} cafe việt tiếngviệt\n",
    );
    let mut query = request(&dir.0, "cat");
    query.options.whole_word = true;
    let (events, _) = run(&query);
    assert_eq!(
        events[0]
            .matches
            .iter()
            .map(|m| m.preview[..m.preview_match.start].chars().count())
            .collect::<Vec<_>>(),
        [11]
    );
    query.pattern = "cafe".into();
    let (events, _) = run(&query);
    let [m] = events[0].matches.as_slice() else {
        panic!("wanted only the precomposed-free 'cafe'")
    };
    assert_eq!(&m.preview[m.preview_match.end..][..1], " ");
    query.pattern = "việt".into();
    let (events, _) = run(&query);
    assert_eq!(events[0].matches.len(), 1);
}

#[test]
fn cancelling_from_another_thread_returns_promptly() {
    use std::{
        sync::{
            atomic::{AtomicUsize, Ordering},
            mpsc,
        },
        thread,
        time::{Duration, Instant},
    };

    let dir = TestDirectory::new();
    // One match per file keeps the total far below the match cap, so only
    // cancellation can stop the walk early.
    let text = "filler ".repeat(2000) + "needle\n";
    for i in 0..1000 {
        write(&dir.0, &format!("dir-{}/file-{i}.txt", i / 50), &text);
    }
    let cancelled = AtomicBool::new(false);
    let delivered = AtomicUsize::new(0);
    let (first, wait_first) = mpsc::channel();
    let first = Mutex::new(Some(first));
    let (summary, latency) = thread::scope(|scope| {
        let job = scope.spawn(|| {
            let summary = search_project(&request(&dir.0, "needle"), &cancelled, &|event| {
                delivered.fetch_add(1, Ordering::Relaxed);
                if let Some(first) = first.lock().unwrap().take() {
                    first.send(()).unwrap();
                }
                drop(event);
            })
            .unwrap();
            (summary, Instant::now())
        });
        wait_first.recv_timeout(Duration::from_secs(30)).unwrap();
        let requested = Instant::now();
        cancelled.store(true, Ordering::Relaxed);
        let (summary, returned) = job.join().unwrap();
        (summary, returned.duration_since(requested))
    });
    assert!(summary.cancelled);
    let files = delivered.into_inner();
    println!("cancel latency: {latency:?}, files reported: {files}/1000");
    assert!(files < 1000, "all {files} files were reported after cancel");
    assert!(
        latency < Duration::from_millis(500),
        "search took {latency:?} to stop after cancel"
    );
}

#[test]
fn overlay_text_replaces_the_disk_text_of_a_visited_file() {
    let dir = TestDirectory::new();
    write(&dir.0, "open.ts", "needle on disk");
    let (events, summary) = run_overlay(&request(&dir.0, "needle"), |_| {
        Some(Buffer::new("first\r\ntiếng needle in buffer\r\n"))
    });
    assert_eq!(paths(&events), [Path::new("open.ts")]);
    assert!(!events[0].read_only);
    assert_eq!(events[0].matches.len(), 1);
    let found = &events[0].matches[0];
    let start = "first\ntiếng ".len();
    assert_eq!(found.range, start..start + "needle".len());
    assert_eq!(found.preview, "tiếng needle in buffer");
    assert_eq!(summary.files_searched, 1);
}

#[test]
fn a_match_that_exists_only_in_the_buffer_is_found() {
    let dir = TestDirectory::new();
    write(&dir.0, "open.ts", "disk");
    write(&dir.0, "closed.ts", "needle on disk");
    let (events, summary) = run_overlay(&request(&dir.0, "needle"), |path| {
        (path == Path::new("open.ts")).then(|| Buffer::new("needle in buffer"))
    });
    assert_eq!(paths(&events), ["closed.ts", "open.ts"].map(Path::new));
    assert_eq!(events[0].matches[0].preview, "needle on disk");
    assert_eq!(events[1].matches[0].preview, "needle in buffer");
    assert_eq!(summary.files_searched, 2);
}

#[test]
fn a_buffer_without_the_match_hides_the_disk_match() {
    let dir = TestDirectory::new();
    write(&dir.0, "open.ts", "needle on disk");
    let (events, summary) = run_overlay(&request(&dir.0, "needle"), |_| {
        Some(Buffer::new("removed from buffer"))
    });
    assert!(events.is_empty());
    assert_eq!(summary.matches, 0);
    assert_eq!(summary.files_searched, 1);
}

#[test]
fn gitignore_and_masks_still_decide_whether_an_overlaid_file_is_visited() {
    let dir = TestDirectory::new();
    write(&dir.0, "src/.gitignore", "generated.ts\n");
    for path in [
        "src/generated.ts",
        "src/main.spec.ts",
        "src/main.ts",
        "src/main.js",
    ] {
        write(&dir.0, path, "disk");
    }
    let mut query = request(&dir.0, "needle");
    query.include.push("*.ts".into());
    query.exclude.push("*.spec.ts".into());
    let (events, summary) = run_overlay(&query, |_| Some(Buffer::new("needle")));
    assert_eq!(paths(&events), [Path::new("src/main.ts")]);
    assert_eq!(summary.files_searched, 1);
}

#[test]
fn the_overlay_is_asked_with_root_relative_paths_and_only_for_visited_files() {
    let dir = TestDirectory::new();
    for path in [
        "src/open.ts",
        "src/closed.ts",
        "dist/out.ts",
        "src/readme.txt",
    ] {
        write(&dir.0, path, "no match");
    }
    let mut query = request(&dir.0, "needle");
    query.include.push("*.ts".into());
    query.exclude.push("dist/**".into());
    let asked = Mutex::new(Vec::new());
    let (events, _) = run_overlay(&query, |path| {
        asked.lock().unwrap().push(path.to_owned());
        (path == Path::new("src/open.ts")).then(|| Buffer::new("needle"))
    });
    let mut asked = asked.into_inner().unwrap();
    asked.sort();
    assert_eq!(asked, ["src/closed.ts", "src/open.ts"].map(PathBuf::from));
    assert_eq!(paths(&events), [Path::new("src/open.ts")]);
}

#[test]
fn an_overlaid_file_is_scanned_even_when_its_disk_bytes_are_binary_or_too_large() {
    let dir = TestDirectory::new();
    write(&dir.0, "binary.ts", b"\0needle");
    fs::File::create(dir.0.join("large.ts"))
        .unwrap()
        .set_len(16 * 1024 * 1024 + 1)
        .unwrap();
    let query = request(&dir.0, "needle");
    let (disk_events, disk) = run(&query);
    assert!(disk_events.is_empty());
    assert_eq!((disk.skipped_binary, disk.skipped_too_large), (1, 1));
    let (events, summary) = run_overlay(&query, |_| Some(Buffer::new("needle")));
    assert_eq!(paths(&events), ["binary.ts", "large.ts"].map(Path::new));
    assert!(events.iter().all(|event| !event.read_only));
    assert_eq!(summary.files_searched, 2);
    assert_eq!((summary.skipped_binary, summary.skipped_too_large), (0, 0));
}

#[test]
fn the_replacement_preview_is_computed_from_the_overlay_text() {
    let dir = TestDirectory::new();
    write(&dir.0, "open.ts", "disk-42");
    let mut query = request(&dir.0, r"(\w+)-(\d+)");
    query.options.regex = true;
    query.replace_with = Some("$2:$1".into());
    let (events, _) = run_overlay(&query, |_| Some(Buffer::new("draft-17")));
    assert_eq!(paths(&events), [Path::new("open.ts")]);
    let found = &events[0].matches[0];
    assert_eq!(found.matched, "draft-17");
    assert_eq!(found.replacement.as_deref(), Some("17:draft"));
}

#[test]
fn the_match_cap_and_cancellation_apply_to_overlaid_files() {
    use std::sync::atomic::Ordering;

    let dir = TestDirectory::new();
    write(&dir.0, "open.ts", "disk");
    let query = request(&dir.0, "needle");
    let buffer = Buffer::new(&"needle ".repeat(20_001));
    let (events, summary) = run_overlay(&query, |_| Some(buffer.snapshot()));
    assert_eq!(paths(&events), [Path::new("open.ts")]);
    assert_eq!(events[0].matches.len(), 20_000);
    assert_eq!(summary.matches, 20_000);
    assert!(summary.capped);
    assert!(!summary.cancelled);

    let cancelled = AtomicBool::new(false);
    let summary = search_project_with_overlay(
        &query,
        &|_| {
            cancelled.store(true, Ordering::Relaxed);
            Some(buffer.snapshot())
        },
        &cancelled,
        &|_| panic!("cancelled overlay delivered a result"),
    )
    .unwrap();
    assert!(summary.cancelled);
    assert_eq!(summary.matches, 0);
}

#[test]
fn a_file_deleted_on_disk_is_not_searched_through_its_overlay() {
    let dir = TestDirectory::new();
    write(&dir.0, "deleted.ts", "needle on disk");
    let buffer = Buffer::new("needle in buffer");
    fs::remove_file(dir.0.join("deleted.ts")).unwrap();
    let (events, summary) = run_overlay(&request(&dir.0, "needle"), |path| {
        assert_ne!(path, Path::new("deleted.ts"));
        Some(buffer.snapshot())
    });
    assert!(events.is_empty());
    assert_eq!(summary.files_searched, 0);
}

#[test]
fn an_overlay_fingerprint_cannot_authorize_replacement_in_an_empty_disk_file() {
    let dir = TestDirectory::new();
    write(&dir.0, "open.ts", "");
    let mut query = request(&dir.0, "^");
    query.options.regex = true;
    let (events, _) = run_overlay(&query, |_| Some(Buffer::new("unsaved")));
    assert_eq!(paths(&events), [Path::new("open.ts")]);
    assert_eq!(events[0].matches[0].range, 0..0);
    let applied = replace_in_files(&ReplaceRequest {
        root: query.root,
        pattern: query.pattern,
        options: query.options,
        replace_with: "inserted".into(),
        files: vec![FileSelection {
            path: events[0].path.clone(),
            fingerprint: events[0].fingerprint,
            ranges: vec![events[0].matches[0].range.clone()],
        }],
    })
    .unwrap();
    assert_eq!(applied[0].outcome, ReplaceOutcome::Stale);
    assert!(fs::read(dir.0.join("open.ts")).unwrap().is_empty());
}

#[test]
fn line_identity_survives_trimmed_whitespace_and_covers_the_unshown_tail() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("a.txt");
    let request = SearchRequest {
        root: root.path().canonicalize().unwrap(),
        pattern: "needle".into(),
        options: SearchOptions::default(),
        include: vec![],
        exclude: vec![],
        include_node_modules: false,
        replace_with: None,
    };
    let line = format!("needle needle {} before", "x".repeat(512));
    let search = |text: &str| {
        fs::write(&path, text).unwrap();
        let hits = Mutex::new(Vec::new());
        search_project(&request, &AtomicBool::new(false), &|file| {
            hits.lock().unwrap().extend(file.matches);
        })
        .unwrap();
        hits.into_inner().unwrap()
    };
    let before = search(&line);
    let moved = search(&format!("prefix\n  {line}  "));
    let changed = search(&line.replace("before", "after"));
    assert_eq!(before[0].line_hash, before[1].line_hash);
    assert_eq!(before[0].line_hash, moved[0].line_hash);
    assert_eq!(before[0].preview, changed[0].preview);
    assert_ne!(before[0].line_hash, changed[0].line_hash);
}

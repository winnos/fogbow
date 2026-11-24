use std::{
    fs,
    path::PathBuf,
    sync::Barrier,
    thread,
    time::{Duration, UNIX_EPOCH},
};

use sha2::{Digest, Sha256};
use tempest_runany::{EntryKind, HISTORY_LIMIT, History, HistoryEntry};

struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
    support: PathBuf,
    history: History,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project");
        let support = temp.path().join("support");
        fs::create_dir(&root).unwrap();
        let history = History::open(&support, &root).unwrap();
        Self {
            _temp: temp,
            root,
            support,
            history,
        }
    }

    fn file(&self) -> PathBuf {
        let root = self.root.canonicalize().unwrap();
        let hash = Sha256::digest(root.as_os_str().as_encoded_bytes());
        self.support.join(format!("run-anything/v1/{hash:x}.json"))
    }

    fn record(&self, line: &str) {
        self.history
            .record(line, EntryKind::Command, UNIX_EPOCH)
            .unwrap();
    }
}

#[test]
fn stores_under_the_hashed_canonical_root() {
    let fixture = Fixture::new();
    #[cfg(unix)]
    let alias = {
        let alias = fixture.root.with_file_name("alias");
        std::os::unix::fs::symlink(&fixture.root, &alias).unwrap();
        alias
    };
    #[cfg(not(unix))]
    let alias = fixture.root.join(".");
    let history = History::open(&fixture.support, &alias).unwrap();
    history
        .record("echo ready", EntryKind::Command, UNIX_EPOCH)
        .unwrap();
    let json: serde_json::Value =
        serde_json::from_slice(&fs::read(fixture.file()).unwrap()).unwrap();
    assert_eq!(
        json,
        serde_json::json!({"version": 1, "entries": [
            {"line": "echo ready", "kind": "command", "last_run_ms": 0, "count": 1}
        ]})
    );
    assert_eq!(history.entries(), fixture.history.entries());
}

#[cfg(unix)]
#[test]
fn creates_a_private_directory_and_file() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = Fixture::new();
    fixture.record("echo private");
    for (path, mode) in [
        (fixture.support.join("run-anything"), 0o700),
        (fixture.file(), 0o600),
    ] {
        assert_eq!(
            fs::metadata(path).unwrap().permissions().mode() & 0o777,
            mode
        );
    }
}

#[test]
fn orders_most_recent_first_and_counts_repeats() {
    let fixture = Fixture::new();
    fixture
        .history
        .record("Build", EntryKind::Config, UNIX_EPOCH)
        .unwrap();
    fixture.record("echo ready");
    fixture
        .history
        .record(
            "Build",
            EntryKind::Config,
            UNIX_EPOCH + Duration::from_millis(90),
        )
        .unwrap();
    let entries = fixture.history.entries();
    assert_eq!(entries.len(), 2);
    assert_eq!(
        entries[0],
        HistoryEntry {
            line: "Build".into(),
            kind: EntryKind::Config,
            package_dir: None,
            last_run_ms: 90,
            count: 2
        }
    );
    assert_eq!(entries[1].line, "echo ready");
    assert_eq!(entries[1].count, 1);
}

#[test]
fn caps_at_fifty_entries() {
    let fixture = Fixture::new();
    for i in 0..55 {
        fixture.record(&format!("echo {i}"));
    }
    let entries = fixture.history.entries();
    assert_eq!(entries.len(), 50);
    assert_eq!(entries.len(), HISTORY_LIMIT);
    assert_eq!(entries[0].line, "echo 54");
    assert_eq!(entries[49].line, "echo 5");
}

#[test]
fn skips_lines_that_start_with_an_assignment() {
    let fixture = Fixture::new();
    fixture.record("TOKEN=example npm publish");
    fixture.record("\tTOKEN='two words' npm publish");
    assert!(!fixture.file().exists());
    fixture.record("echo A-1=non-assignment");
    assert_eq!(fixture.history.entries()[0].line, "echo A-1=non-assignment");
}

#[test]
fn skips_lines_typed_with_a_leading_space() {
    let fixture = Fixture::new();
    fixture.record(" echo private");
    assert!(!fixture.file().exists());
    fixture.record("echo public");
    assert_eq!(fixture.history.entries()[0].line, "echo public");
}

#[test]
fn skips_export_and_env_assignments() {
    let fixture = Fixture::new();
    for line in [
        "export TOKEN=example && npm publish",
        "env TOKEN=example npm publish",
        "echo A=1",
        "true;TOKEN=example npm publish",
        "echo 'A=1'",
    ] {
        fixture.record(line);
    }
    assert!(!fixture.file().exists());
}

#[test]
fn reads_a_missing_or_corrupt_file_as_empty() {
    let fixture = Fixture::new();
    assert!(fixture.history.entries().is_empty());
    for invalid in [
        "broken",
        r#"{"version":2,"entries":[{"line":"echo ready","kind":"command","last_run_ms":0,"count":1}]}"#,
    ] {
        fs::write(fixture.file(), invalid).unwrap();
        assert!(fixture.history.entries().is_empty());
    }
}

#[test]
fn replaces_a_corrupt_file_on_the_next_record() {
    let fixture = Fixture::new();
    fs::write(fixture.file(), "broken").unwrap();
    fixture.record("echo ready");
    assert_eq!(fixture.history.entries()[0].line, "echo ready");
}

#[test]
fn keeps_projects_separate() {
    let fixture = Fixture::new();
    let other = fixture.root.with_file_name("other");
    fs::create_dir(&other).unwrap();
    let other = History::open(&fixture.support, &other).unwrap();
    fixture.record("echo first");
    other
        .record("echo second", EntryKind::Command, UNIX_EPOCH)
        .unwrap();
    assert_eq!(fixture.history.entries()[0].line, "echo first");
    assert_eq!(other.entries()[0].line, "echo second");
}

#[test]
fn two_handles_keep_each_others_entries() {
    let fixture = Fixture::new();
    let other = History::open(&fixture.support, &fixture.root).unwrap();
    let ready = Barrier::new(2);
    thread::scope(|scope| {
        scope.spawn(|| {
            ready.wait();
            fixture.record("echo first");
        });
        scope.spawn(|| {
            ready.wait();
            other
                .record("echo second", EntryKind::Command, UNIX_EPOCH)
                .unwrap();
        });
    });
    let entries = fixture.history.entries();
    assert_eq!(entries, other.entries());
    let mut lines: Vec<_> = entries.iter().map(|entry| entry.line.as_str()).collect();
    lines.sort_unstable();
    assert_eq!(lines, ["echo first", "echo second"]);
}

#[test]
fn reports_a_write_failure() {
    let fixture = Fixture::new();
    let directory = fixture.support.join("run-anything/v1");
    fs::remove_dir(&directory).unwrap();
    fs::write(directory, "not a directory").unwrap();
    assert!(
        fixture
            .history
            .record("echo ready", EntryKind::Command, UNIX_EPOCH)
            .is_err()
    );
}

#[test]
fn concurrent_records_of_one_line_count_every_run() {
    const WRITERS: usize = 8;
    const RUNS: usize = 10;
    let fixture = Fixture::new();
    let handles: Vec<_> = (0..WRITERS)
        .map(|_| History::open(&fixture.support, &fixture.root).unwrap())
        .collect();
    let ready = Barrier::new(WRITERS);
    thread::scope(|scope| {
        for handle in &handles {
            let ready = &ready;
            scope.spawn(move || {
                ready.wait();
                for _ in 0..RUNS {
                    handle
                        .record("npm test", EntryKind::Command, UNIX_EPOCH)
                        .unwrap();
                }
            });
        }
    });
    let entries = fixture.history.entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].count, (WRITERS * RUNS) as u32);
}

#[test]
fn concurrent_records_of_distinct_lines_lose_none() {
    const WRITERS: usize = 8;
    const LINES: usize = 5;
    let fixture = Fixture::new();
    let handles: Vec<_> = (0..WRITERS)
        .map(|_| History::open(&fixture.support, &fixture.root).unwrap())
        .collect();
    let ready = Barrier::new(WRITERS);
    thread::scope(|scope| {
        for (writer, handle) in handles.iter().enumerate() {
            let ready = &ready;
            scope.spawn(move || {
                ready.wait();
                for line in 0..LINES {
                    handle
                        .record(
                            &format!("echo {writer}-{line}"),
                            EntryKind::Command,
                            UNIX_EPOCH,
                        )
                        .unwrap();
                }
            });
        }
    });
    let mut lines: Vec<_> = fixture
        .history
        .entries()
        .into_iter()
        .map(|entry| entry.line)
        .collect();
    lines.sort_unstable();
    let mut expected: Vec<_> = (0..WRITERS)
        .flat_map(|writer| (0..LINES).map(move |line| format!("echo {writer}-{line}")))
        .collect();
    expected.sort_unstable();
    assert_eq!(lines, expected);
}

#[test]
fn reads_truncated_empty_and_misshapen_files_as_empty_and_recovers() {
    let fixture = Fixture::new();
    for invalid in [
        "",
        "{",
        r#"{"version":1,"entries":[{"line":"echo ready","kind":"command","last_run_ms":0,"cou"#,
        r#"{"version":1,"entries":null}"#,
        r#"{"version":1,"entries":[{"line":7,"kind":"command","last_run_ms":0,"count":1}]}"#,
        r#"{"version":1,"entries":[{"line":"x","kind":"shell","last_run_ms":0,"count":1}]}"#,
        r#"{"version":1,"entries":[{"line":"x","kind":"command","last_run_ms":-1,"count":1}]}"#,
        r#"{"entries":[]}"#,
        "[]",
        "\u{feff}{\"version\":1,\"entries\":[]}",
    ] {
        fs::write(fixture.file(), invalid).unwrap();
        assert!(fixture.history.entries().is_empty(), "{invalid}");
        fixture.record("echo ready");
        let entries = fixture.history.entries();
        assert_eq!(entries.len(), 1, "{invalid}");
        assert_eq!(entries[0].line, "echo ready");
        assert_eq!(entries[0].count, 1, "{invalid}");
    }
}

#[test]
fn reads_an_unreadable_path_as_empty_and_reports_the_write() {
    let fixture = Fixture::new();
    fs::create_dir(fixture.file()).unwrap();
    assert!(fixture.history.entries().is_empty());
    assert!(
        fixture
            .history
            .record("echo ready", EntryKind::Command, UNIX_EPOCH)
            .is_err()
    );
}

#[test]
fn keeps_only_the_newest_fifty_from_an_oversized_file() {
    let fixture = Fixture::new();
    let entries: Vec<_> = (0..HISTORY_LIMIT + 10)
        .map(|index| HistoryEntry {
            line: format!("echo {index}"),
            kind: EntryKind::Command,
            package_dir: None,
            last_run_ms: 0,
            count: 1,
        })
        .collect();
    fs::write(
        fixture.file(),
        serde_json::to_vec(&serde_json::json!({"version": 1, "entries": entries})).unwrap(),
    )
    .unwrap();
    let read = fixture.history.entries();
    assert_eq!(read.len(), HISTORY_LIMIT);
    assert_eq!(read[0].line, "echo 0");
    assert_eq!(
        read[HISTORY_LIMIT - 1].line,
        format!("echo {}", HISTORY_LIMIT - 1)
    );
    fixture.record("echo new");
    let read = fixture.history.entries();
    assert_eq!(read.len(), HISTORY_LIMIT);
    assert_eq!(read[0].line, "echo new");
    assert_eq!(
        read[HISTORY_LIMIT - 1].line,
        format!("echo {}", HISTORY_LIMIT - 2)
    );
}

#[test]
fn saturates_the_run_count() {
    let fixture = Fixture::new();
    fs::write(
        fixture.file(),
        format!(
            r#"{{"version":1,"entries":[{{"line":"echo ready","kind":"command","last_run_ms":0,"count":{}}}]}}"#,
            u32::MAX
        ),
    )
    .unwrap();
    fixture.record("echo ready");
    assert_eq!(fixture.history.entries()[0].count, u32::MAX);
}

#[test]
fn skips_assignments_after_any_shell_separator() {
    let fixture = Fixture::new();
    for line in [
        "echo $(TOKEN=example cmd)",
        "echo `TOKEN=example cmd`",
        "true | TOKEN=example cmd",
        "true||TOKEN=example cmd",
        "true\nTOKEN=example cmd",
        "_TOKEN=example cmd",
        "readonly TOKEN=example",
    ] {
        fixture.record(line);
        assert!(!fixture.file().exists(), "{line:?}");
    }
}

#[test]
fn records_lines_whose_equals_sign_is_not_an_assignment() {
    let fixture = Fixture::new();
    for line in [
        "git log --format=%H",
        "npm run build -- --mode=production",
        "echo 1A=x",
        "echo =value",
        "test a == b",
    ] {
        fixture.record(line);
        assert_eq!(fixture.history.entries()[0].line, line, "{line:?}");
    }
}

#[test]
fn skips_long_credential_flags_with_equals_values() {
    let fixture = Fixture::new();
    for flag in ["password", "passwd", "token", "secret", "api-key"] {
        fixture.record(&format!("tool --{flag}=example"));
        assert!(!fixture.file().exists(), "--{flag}=value reached history");
    }
}

#[test]
fn skips_long_credential_flags_with_separate_values() {
    let fixture = Fixture::new();
    for flag in ["password", "passwd", "token", "secret", "api-key"] {
        fixture.record(&format!("tool --{flag} 'example'"));
        assert!(!fixture.file().exists(), "--{flag} value reached history");
    }
}

#[test]
fn skips_an_attached_short_password_flag() {
    let fixture = Fixture::new();
    fixture.record("tool -pexample");
    assert!(!fixture.file().exists());
}

#[test]
fn skips_an_authorization_header() {
    let fixture = Fixture::new();
    fixture.record("curl -H 'authorization: Basic example' https://example.test");
    assert!(!fixture.file().exists());
}

#[test]
fn skips_a_bearer_token() {
    let fixture = Fixture::new();
    fixture.record("tool 'Bearer example'");
    assert!(!fixture.file().exists());
}

#[test]
fn skips_url_userinfo_with_a_password() {
    let fixture = Fixture::new();
    fixture.record("git clone 'https://user:example@example.test/repo'");
    assert!(!fixture.file().exists());
}

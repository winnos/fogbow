use std::{ffi::OsString, fs, io::ErrorKind, path::Path};

use tempest_git::{BlameMoves, BlameOptions, Cancel, GitError};
use tempest_process::ProcessError;

use crate::support::Fixture;

fn oid(f: &Fixture) -> String {
    String::from_utf8(f.git(&["rev-parse", "HEAD"]))
        .unwrap()
        .trim_end()
        .to_owned()
}

#[test]
fn attributes_lines_to_commits_and_authors() {
    let f = Fixture::new();
    let path = Path::new("file");
    fs::write(f.root.join(path), "one\ntwo\nthree\n").unwrap();
    f.commit_at("base", 1_700_000_001);
    let base = oid(&f);
    f.git(&["config", "user.name", "Second Author"]);
    f.git(&["config", "user.email", "second@example.invalid"]);
    fs::write(f.root.join(path), "one\nchanged\nthree\n").unwrap();
    f.commit_at("second", 1_700_000_002);
    let second = oid(&f);
    f.git(&["config", "user.name", "Tempest Test"]);
    fs::write(f.root.join(path), "one\nchanged\nthird\n").unwrap();
    f.commit_at("third", 1_700_000_003);
    let third = oid(&f);
    let result = f
        .open(&f.root)
        .blame(path, &BlameOptions::default())
        .unwrap();
    assert_eq!(result.lines.len(), 3);
    for (line, expected) in result.lines.iter().zip([base, second, third]) {
        assert_eq!(result.commits[line.commit].oid, expected);
    }
    let first = &result.commits[result.lines[0].commit];
    assert!(first.boundary);
    assert!(first.previous.is_none());
    let two = &result.commits[result.lines[1].commit];
    assert_eq!(two.author_name, "Second Author");
    assert_eq!(two.author_email, "second@example.invalid");
    assert_eq!(two.author_time, 1_700_000_002);
    assert_eq!(two.author_tz, "+0000");
    assert_eq!(two.summary, "second");
    assert!(!two.uncommitted);
}

#[test]
fn working_edits_and_unsaved_content_use_the_zero_commit() {
    let f = Fixture::new();
    let path = Path::new("file");
    fs::write(f.root.join(path), "base\n").unwrap();
    f.commit_all("base");
    let repo = f.open(&f.root);
    fs::write(f.root.join(path), "base\nworking\n").unwrap();
    let working = repo.blame(path, &BlameOptions::default()).unwrap();
    assert!(!working.commits[working.lines[0].commit].uncommitted);
    assert!(working.commits[working.lines[1].commit].uncommitted);
    let unsaved = repo
        .blame(
            path,
            &BlameOptions {
                contents: Some(b"base\nbuffer\n"),
                ..BlameOptions::default()
            },
        )
        .unwrap();
    assert_eq!(unsaved.lines[1].content, b"buffer");
    let pending = &unsaved.commits[unsaved.lines[1].commit];
    assert!(pending.uncommitted);
    assert!(pending.oid.bytes().all(|byte| byte == b'0'));
    assert!(pending.author_name.contains("contents"));
}

#[test]
fn previous_commit_and_original_line_locate_the_older_blame() {
    let f = Fixture::new();
    let path = Path::new("file");
    fs::write(f.root.join(path), "one\nold\nthree\n").unwrap();
    f.commit_all("base");
    let root = oid(&f);
    fs::write(f.root.join(path), "one\nnew\nthree\n").unwrap();
    f.commit_all("edit");
    fs::write(f.root.join(path), "header\none\nnew\nthree\n").unwrap();
    f.commit_all("shift");
    let repo = f.open(&f.root);
    let result = repo.blame(path, &BlameOptions::default()).unwrap();
    let new_line = &result.lines[2];
    assert_eq!((new_line.orig_line, new_line.final_line), (2, 3));
    let (revision, filename) = result.commits[new_line.commit].previous.as_ref().unwrap();
    assert_eq!(*revision, root);
    let older = repo
        .blame(
            filename,
            &BlameOptions {
                revision: Some(revision),
                ..BlameOptions::default()
            },
        )
        .unwrap();
    let older_line = older
        .lines
        .iter()
        .find(|line| line.final_line == new_line.orig_line)
        .unwrap();
    assert_eq!(older_line.content, b"old");
    assert_eq!(older.commits[older_line.commit].oid, root);
}

#[test]
fn ignore_whitespace_skips_an_indentation_only_commit() {
    let f = Fixture::new();
    let path = Path::new("file");
    fs::write(f.root.join(path), "line\n").unwrap();
    f.commit_all("base");
    let base = oid(&f);
    fs::write(f.root.join(path), "  line\n").unwrap();
    f.commit_all("indent");
    let repo = f.open(&f.root);
    let default = repo.blame(path, &BlameOptions::default()).unwrap();
    assert_eq!(default.commits[default.lines[0].commit].summary, "indent");
    let ignored = repo
        .blame(
            path,
            &BlameOptions {
                ignore_whitespace: true,
                ..BlameOptions::default()
            },
        )
        .unwrap();
    assert_eq!(ignored.commits[ignored.lines[0].commit].oid, base);
}

#[test]
fn move_detection_attributes_a_block_reordered_within_its_file() {
    let f = Fixture::new();
    let path = Path::new("file");
    let moving = "this long line has enough alphanumeric characters to be traced\n";
    let rest = "stable one\nstable two\nstable three\nstable four\n";
    fs::write(f.root.join(path), format!("{moving}{rest}")).unwrap();
    f.commit_all("base");
    fs::write(f.root.join(path), format!("{rest}{moving}")).unwrap();
    f.commit_all("move");
    let repo = f.open(&f.root);
    let normal = repo.blame(path, &BlameOptions::default()).unwrap();
    assert_eq!(normal.commits[normal.lines[4].commit].summary, "move");
    let moved = repo
        .blame(
            path,
            &BlameOptions {
                moves: BlameMoves::WithinFile,
                ..BlameOptions::default()
            },
        )
        .unwrap();
    let line = &moved.lines[4];
    assert_eq!(line.orig_line, 1);
    assert_eq!(moved.commits[line.commit].summary, "base");
}

#[test]
fn blame_preserves_raw_content_and_unquotes_the_origin_filename() {
    let f = Fixture::new();
    let original = Path::new("odd\t\"name");
    fs::write(f.root.join(original), b"one\r\ntwo\x81\n").unwrap();
    f.commit_all("base");
    f.git(&[
        OsString::from("mv"),
        original.as_os_str().to_owned(),
        "renamed".into(),
    ]);
    f.commit_all("rename");
    let result = f
        .open(&f.root)
        .blame(Path::new("renamed"), &BlameOptions::default())
        .unwrap();
    assert_eq!(result.lines[0].content, b"one\r");
    assert_eq!(result.lines[1].content, b"two\x81");
    assert_eq!(result.lines[0].commit, result.lines[1].commit);
    assert_eq!(result.commits[result.lines[0].commit].filename, original);
}

#[test]
fn blame_uses_original_lines_even_with_a_configured_textconv_driver() {
    let f = Fixture::new();
    let path = Path::new("file");
    fs::write(f.root.join(".gitattributes"), "file diff=probe\n").unwrap();
    fs::write(f.root.join(path), "one\ntwo\n").unwrap();
    f.commit_all("base");
    f.hook(
        "textconv-probe",
        "printf invoked > .git/textconv-ran; printf 'converted\\n'",
    );
    f.git(&["config", "diff.probe.textconv", ".git/hooks/textconv-probe"]);
    let result = f
        .open(&f.root)
        .blame(path, &BlameOptions::default())
        .unwrap();
    assert_eq!(
        result
            .lines
            .iter()
            .map(|line| line.content.as_slice())
            .collect::<Vec<_>>(),
        [b"one", b"two"]
    );
    assert!(!f.root.join(".git/textconv-ran").exists());
}

#[test]
fn blame_errors_for_untracked_paths_and_rejects_revision_syntax_before_spawn() {
    let f = Fixture::new();
    fs::write(f.root.join("file"), "base\n").unwrap();
    f.commit_all("base");
    let path = Path::new("untracked");
    fs::write(f.root.join(path), "untracked\n").unwrap();
    let repo = f.open(&f.root);
    assert!(matches!(
        repo.blame(path, &BlameOptions::default()),
        Err(GitError::Failed { .. })
    ));
    fs::remove_file(&f.marker).unwrap();
    assert!(matches!(
        repo.blame(
            Path::new("file"),
            &BlameOptions {
                revision: Some("HEAD~1"),
                ..BlameOptions::default()
            }
        ),
        Err(GitError::Failed { .. })
    ));
    assert!(!f.marker.exists());
}

#[test]
fn previous_names_the_old_path_when_a_line_changed_in_the_rename_commit() {
    let f = Fixture::new();
    fs::write(f.root.join("old"), "one\ntwo\nthree\nfour\nfive\n").unwrap();
    f.commit_all("base");
    let base = oid(&f);
    f.git(&["mv", "old", "new"]);
    fs::write(f.root.join("new"), "one\ntwo\nTHREE\nfour\nfive\n").unwrap();
    f.commit_all("rename and edit");
    let renamed = oid(&f);
    let repo = f.open(&f.root);
    let result = repo
        .blame(Path::new("new"), &BlameOptions::default())
        .unwrap();
    let edited = &result.commits[result.lines[2].commit];
    assert_eq!(edited.oid, renamed);
    assert_eq!(edited.filename, Path::new("new"));
    assert_eq!(edited.previous, Some((base.clone(), "old".into())));
    let kept = &result.commits[result.lines[0].commit];
    assert_eq!(kept.oid, base);
    assert_eq!(kept.filename, Path::new("old"));
    let older = repo
        .blame(
            Path::new("old"),
            &BlameOptions {
                revision: Some(&base),
                ..BlameOptions::default()
            },
        )
        .unwrap();
    assert_eq!(
        older.lines[result.lines[2].orig_line as usize - 1].content,
        b"three"
    );
}

#[test]
fn blame_rejects_revision_with_contents_before_spawning_git() {
    let f = Fixture::new();
    let path = Path::new("file");
    fs::write(f.root.join(path), "base\n").unwrap();
    f.commit_all("base");
    let repo = f.open(&f.root);
    let revision = oid(&f);
    fs::remove_file(&f.marker).unwrap();
    let result = repo.blame(
        path,
        &BlameOptions {
            revision: Some(&revision),
            contents: Some(b"base\nbuffer\n"),
            ..BlameOptions::default()
        },
    );
    assert!(
        !f.marker.exists(),
        "Git was spawned for incompatible options: {result:?}"
    );
    assert!(
        matches!(result, Err(GitError::Failed { code: None, stderr }) if stderr == "Blame cannot combine a revision with unsaved contents")
    );
}

#[test]
fn a_cancelled_blame_returns_interruption() {
    let f = Fixture::new();
    f.commit_file("file", "base\n", "base");
    let repo = f.open(&f.root);
    let cancel = Cancel::new();
    cancel.cancel();
    fs::remove_file(&f.marker).unwrap();
    let result = repo.blame_cancellable(Path::new("file"), &BlameOptions::default(), &cancel);
    assert!(
        matches!(result, Err(GitError::Process(ProcessError::Io(ref error))) if error.kind() == ErrorKind::Interrupted),
        "{result:?}"
    );
    assert!(!f.marker.exists());
}

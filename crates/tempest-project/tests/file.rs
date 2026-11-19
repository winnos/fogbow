mod support;

use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    time::{Duration, SystemTime},
};
use support::TestDirectory;
use tempest_project::{DocumentKey, SaveError, open_file};
use tempest_text::{Buffer, LineEnding};

fn change_disk(path: &std::path::Path, known_mtime: SystemTime) {
    fs::write(path, "outside").unwrap();
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(known_mtime + Duration::from_secs(2))
        .unwrap();
}

#[test]
fn open_invalid_utf8_is_read_only_with_reason() {
    let root = TestDirectory::new();
    let path = root.0.join("invalid.ts");
    fs::write(&path, b"a\xffb\r\n").unwrap();
    let mut opened = open_file(&path).unwrap();
    assert_eq!(opened.buffer.to_string(), "a�b\n");
    let reason = opened.disk.read_only_reason().unwrap();
    assert!(reason.contains("UTF-8") && reason.contains("byte 1"));
    let known_mtime = opened.disk.known_mtime();
    assert!(matches!(
        opened.disk.save(&Buffer::new("replacement"), true),
        Err(SaveError::ReadOnly(_))
    ));
    assert_eq!(fs::read(&path).unwrap(), b"a\xffb\r\n");
    assert_eq!(opened.disk.known_mtime(), known_mtime);
}

#[test]
fn save_restores_crlf_bytes_exactly() {
    let root = TestDirectory::new();
    let path = root.0.join("crlf.ts");
    fs::write(&path, "tiếng\r\nviệt\r\n").unwrap();
    let mut opened = open_file(&path).unwrap();
    assert_eq!(opened.buffer.line_ending(), LineEnding::Crlf);
    assert_eq!(opened.buffer.to_string(), "tiếng\nviệt\n");
    opened.buffer.insert(0, "//\n").unwrap();
    opened.disk.save(&opened.buffer, false).unwrap();
    assert_eq!(
        fs::read(&path).unwrap(),
        "//\r\ntiếng\r\nviệt\r\n".as_bytes()
    );
}

#[test]
fn save_reports_conflict_when_mtime_changed() {
    let root = TestDirectory::new();
    let path = root.0.join("a.ts");
    fs::write(&path, "original").unwrap();
    let mut opened = open_file(&path).unwrap();
    let known = opened.disk.known_mtime();
    change_disk(&path, known);
    assert!(matches!(
        opened.disk.save(&Buffer::new("edit"), false),
        Err(SaveError::Conflict)
    ));
    assert_eq!(fs::read_to_string(&path).unwrap(), "outside");
    assert_eq!(opened.disk.known_mtime(), known);
}

#[test]
fn forced_save_overwrites_after_conflict() {
    let root = TestDirectory::new();
    let path = root.0.join("a.ts");
    fs::write(&path, "original").unwrap();
    let mut opened = open_file(&path).unwrap();
    change_disk(&path, opened.disk.known_mtime());
    assert!(matches!(
        opened.disk.save(&Buffer::new("edit"), false),
        Err(SaveError::Conflict)
    ));
    let saved = opened.disk.save(&Buffer::new("edit"), true).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "edit");
    assert_eq!(opened.disk.known_mtime(), saved);
}

#[test]
fn save_updates_known_mtime() {
    let root = TestDirectory::new();
    let path = root.0.join("a.ts");
    fs::write(&path, "original").unwrap();
    let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(old)
        .unwrap();
    let mut opened = open_file(&path).unwrap();
    assert_eq!(opened.disk.known_mtime(), old);
    let saved = opened.disk.save(&Buffer::new("edit"), false).unwrap();
    assert_ne!(saved, old);
    assert_eq!(opened.disk.known_mtime(), saved);
    assert_eq!(saved, fs::metadata(&path).unwrap().modified().unwrap());
    opened
        .disk
        .save(&Buffer::new("second edit"), false)
        .unwrap();
}

#[test]
fn save_failure_returns_error_and_keeps_known_mtime() {
    let root = TestDirectory::new();
    let path = root.0.join("a.ts");
    fs::write(&path, "original").unwrap();
    let mut opened = open_file(&path).unwrap();
    let known = opened.disk.known_mtime();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).unwrap();
    let result = opened.disk.save(&Buffer::new("edit"), false);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(matches!(result, Err(SaveError::Io(_))));
    assert_eq!(opened.disk.known_mtime(), known);
    assert_eq!(fs::read_to_string(&path).unwrap(), "original");
}

#[test]
fn save_of_file_deleted_on_disk_reports_conflict_or_error_not_panic() {
    let root = TestDirectory::new();
    let path = root.0.join("a.ts");
    fs::write(&path, "original").unwrap();
    let mut opened = open_file(&path).unwrap();
    let known = opened.disk.known_mtime();
    fs::remove_file(&path).unwrap();
    assert!(matches!(
        opened.disk.save(&Buffer::new("edit"), false),
        Err(SaveError::Conflict | SaveError::Io(_))
    ));
    assert!(!path.exists());
    assert_eq!(opened.disk.known_mtime(), known);
    opened.disk.save(&Buffer::new("recreated"), true).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "recreated");
}

#[test]
fn document_key_equal_for_symlink_and_private_var_spellings() {
    let root = TestDirectory::new();
    let path = root.0.join("a.ts");
    fs::write(&path, "").unwrap();
    let link = root.0.join("link.ts");
    symlink(&path, &link).unwrap();
    assert_eq!(
        DocumentKey::new(&path).unwrap(),
        DocumentKey::new(&link).unwrap()
    );
    #[cfg(target_os = "macos")]
    {
        let canonical = fs::canonicalize(&path).unwrap();
        let alternate = std::path::Path::new("/").join(canonical.strip_prefix("/private").unwrap());
        assert_eq!(
            DocumentKey::new(&alternate).unwrap(),
            DocumentKey::new(&canonical).unwrap()
        );
    }
}

#[test]
#[cfg(target_os = "macos")]
fn document_key_equal_for_nfc_and_nfd_spellings() {
    let root = TestDirectory::new();
    let nfc = root.0.join("tiếng.ts");
    let nfd = root.0.join("tie\u{0302}\u{0301}ng.ts");
    fs::write(&nfc, "").unwrap();
    assert_eq!(
        DocumentKey::new(nfc).unwrap(),
        DocumentKey::new(nfd).unwrap()
    );
}

#[test]
fn reload_reads_new_text_line_ending_and_timestamp_without_changing_old_state() {
    let root = TestDirectory::new();
    let path = root.0.join("a.ts");
    fs::write(&path, "original").unwrap();
    let opened = open_file(&path).unwrap();
    let known = opened.disk.known_mtime();
    change_disk(&path, known);
    fs::write(&path, "new\r\ntext\r\n").unwrap();
    let reloaded = opened.disk.reload().unwrap();
    assert_eq!(opened.disk.known_mtime(), known);
    assert_eq!(opened.buffer.to_string(), "original");
    assert_eq!(reloaded.disk.key(), opened.disk.key());
    assert_eq!(reloaded.buffer.to_string(), "new\ntext\n");
    assert_eq!(reloaded.buffer.line_ending(), LineEnding::Crlf);
    assert_eq!(
        reloaded.disk.known_mtime(),
        fs::metadata(path).unwrap().modified().unwrap()
    );
}

#[test]
fn failing_write_preserves_original() {
    if let Some(path) = std::env::var_os("TEMPEST_SAVE_FAILURE_PATH") {
        let path = std::path::PathBuf::from(path);
        let mut opened = open_file(&path).unwrap();
        let known = opened.disk.known_mtime();
        assert!(
            opened
                .disk
                .save(&Buffer::new(&"x".repeat(128 * 1024)), false)
                .is_err()
        );
        assert_eq!(opened.disk.known_mtime(), known);
        assert_eq!(fs::read(&path).unwrap(), b"original");
        return;
    }
    let root = TestDirectory::new();
    let path = root.0.join("original.ts");
    fs::write(&path, "original").unwrap();
    let output = std::process::Command::new("/bin/sh")
        .args(["-c", "ulimit -f 1; trap '' XFSZ; exec \"$@\"", "sh"])
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", "failing_write_preserves_original", "--nocapture"])
        .env("TEMPEST_SAVE_FAILURE_PATH", &path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert_eq!(fs::read(&path).unwrap(), b"original");
    assert_eq!(
        fs::read_dir(&root.0).unwrap().count(),
        1,
        "failed temporary file is removed"
    );
}

#[test]
fn save_replaces_symlink_target_and_preserves_permissions() {
    let root = TestDirectory::new();
    let path = root.0.join("target.ts");
    let link = root.0.join("alias.ts");
    fs::write(&path, "original").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
    symlink(&path, &link).unwrap();
    let mut opened = open_file(&link).unwrap();
    opened.disk.save(&Buffer::new("saved"), false).unwrap();
    assert!(fs::symlink_metadata(link).unwrap().is_symlink());
    assert_eq!(fs::read(&path).unwrap(), b"saved");
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o640
    );
}

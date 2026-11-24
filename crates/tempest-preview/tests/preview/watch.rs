use crate::support::{Sse, start};
use std::{fs, io, time::Duration};

#[test]
fn reloads_when_a_served_file_is_written() {
    let root = tempfile::tempdir().unwrap();
    let sub = root.path().join("assets");
    fs::create_dir(&sub).unwrap();
    let file = sub.join("site.css");
    fs::write(&file, "body {}").unwrap();
    let (server, _lock) = start(root.path());
    let mut stream = Sse::open(&server);
    fs::write(&file, "body { color: red; }").unwrap();
    assert_eq!(stream.paths(), ["assets/site.css"]);
}

#[test]
fn reloads_for_a_folder_ignored_by_a_parent_gitignore() {
    let project = tempfile::tempdir().unwrap();
    fs::write(project.path().join(".gitignore"), "dist/\n").unwrap();
    let root = project.path().join("dist");
    fs::create_dir(&root).unwrap();
    let (server, _lock) = start(&root);
    let mut stream = Sse::open(&server);
    fs::write(root.join("index.html"), "<p>built</p>").unwrap();
    assert_eq!(stream.paths(), ["index.html"]);
}

#[test]
fn start_returns_only_after_the_watcher_is_registered() {
    let root = tempfile::tempdir().unwrap();
    let (server, _lock) = start(root.path());
    let mut stream = Sse::open(&server);
    fs::write(root.path().join("first.txt"), "first write").unwrap();
    assert_eq!(stream.paths(), ["first.txt"]);
}

#[test]
fn reports_removed_files_by_relative_path() {
    let root = tempfile::tempdir().unwrap();
    let sub = root.path().join("assets");
    fs::create_dir(&sub).unwrap();
    let file = sub.join("old.css");
    fs::write(&file, "body {}").unwrap();
    let (server, _lock) = start(root.path());
    let mut stream = Sse::open(&server);
    fs::remove_file(&file).unwrap();
    assert_eq!(stream.paths(), ["assets/old.css"]);
}

#[test]
fn does_not_reload_for_a_file_ignored_by_the_served_root() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join(".gitignore"), "ignored.txt\n").unwrap();
    let (server, _lock) = start(root.path());
    let mut stream = Sse::open(&server);
    stream.set_read_timeout(Duration::from_millis(600));
    fs::write(root.path().join("ignored.txt"), "ignored").unwrap();
    let error = stream.read_chunk().unwrap_err();
    assert!(matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    ));
    stream.set_read_timeout(Duration::from_secs(5));
    fs::write(root.path().join("visible.txt"), "watched").unwrap();
    assert_eq!(stream.paths(), ["visible.txt"]);
}

use crate::support::{Sse, start};
use std::fs;

#[test]
#[ignore = "waits for real FSEvents delivery, which has no latency bound on a loaded host; run scripts/test-native-watch.sh"]
fn reloads_when_a_served_file_is_written() {
    let root = tempfile::tempdir().unwrap();
    let sub = root.path().join("assets");
    fs::create_dir(&sub).unwrap();
    let file = sub.join("site.css");
    fs::write(&file, "body {}").unwrap();
    let (server, _lock) = start(root.path());
    let mut stream = Sse::open(&server);
    fs::write(&file, "body { color: red; }").unwrap();
    stream.wait_for_path("assets/site.css", &[]);
}

#[test]
#[ignore = "waits for real FSEvents delivery, which has no latency bound on a loaded host; run scripts/test-native-watch.sh"]
fn reloads_for_a_folder_ignored_by_a_parent_gitignore() {
    let project = tempfile::tempdir().unwrap();
    fs::write(project.path().join(".gitignore"), "dist/\n").unwrap();
    let root = project.path().join("dist");
    fs::create_dir(&root).unwrap();
    let (server, _lock) = start(&root);
    let mut stream = Sse::open(&server);
    fs::write(root.join("index.html"), "<p>built</p>").unwrap();
    stream.wait_for_path("index.html", &[]);
}

#[test]
#[ignore = "waits for real FSEvents delivery, which has no latency bound on a loaded host; run scripts/test-native-watch.sh"]
fn start_returns_only_after_the_watcher_is_registered() {
    let root = tempfile::tempdir().unwrap();
    let (server, _lock) = start(root.path());
    let mut stream = Sse::open(&server);
    fs::write(root.path().join("first.txt"), "first write").unwrap();
    stream.wait_for_path("first.txt", &[]);
}

#[test]
#[ignore = "waits for real FSEvents delivery, which has no latency bound on a loaded host; run scripts/test-native-watch.sh"]
fn reports_removed_files_by_relative_path() {
    let root = tempfile::tempdir().unwrap();
    let sub = root.path().join("assets");
    fs::create_dir(&sub).unwrap();
    let file = sub.join("old.css");
    fs::write(&file, "body {}").unwrap();
    let (server, _lock) = start(root.path());
    let mut stream = Sse::open(&server);
    fs::remove_file(&file).unwrap();
    stream.wait_for_path("assets/old.css", &[]);
}

#[test]
#[ignore = "waits for real FSEvents delivery, which has no latency bound on a loaded host; run scripts/test-native-watch.sh"]
fn does_not_reload_for_a_file_ignored_by_the_served_root() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join(".gitignore"), "ignored.txt\n").unwrap();
    let (server, _lock) = start(root.path());
    let mut stream = Sse::open(&server);
    fs::write(root.path().join("ignored.txt"), "ignored").unwrap();
    fs::write(root.path().join("visible.txt"), "watched").unwrap();
    // Use a visible write to finish the test while checking each delivered batch.
    stream.wait_for_path("visible.txt", &["ignored.txt"]);
}

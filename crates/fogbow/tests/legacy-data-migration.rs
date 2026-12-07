#[path = "../../fogbow-project/tests/support/migration_snapshot.rs"]
mod migration_snapshot;

use migration_snapshot::snapshot;
use std::{
    fs,
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        self.0.wait().expect("reap Fogbow test process");
    }
}

fn fogbow(home: &Path, temp: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_fogbow"));
    command
        .env("HOME", home)
        .env("TMPDIR", temp)
        .env_remove("FOGBOW_SCENE")
        .stdin(Stdio::null());
    command
}

#[test]
fn normal_launch_migrates_before_opening_settings_and_stores() {
    let home = tempfile::tempdir().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let old = home.path().join("Library/Application Support/Tempest");
    let new = home.path().join("Library/Application Support/Fogbow");
    fs::create_dir_all(&old).unwrap();
    let settings = b"{\"editor.fontSize\": 18}\n";
    fs::write(old.join("settings.json"), settings).unwrap();
    let before = snapshot(&old);
    let mut child = Running(fogbow(home.path(), temp.path()).spawn().unwrap());
    let deadline = Instant::now() + Duration::from_secs(30);
    let marker = new.join(".migration.json");
    while !marker.is_file() {
        assert!(
            child.0.try_wait().unwrap().is_none(),
            "Fogbow exited without publishing {}",
            marker.display()
        );
        assert!(
            Instant::now() < deadline,
            "Fogbow did not publish {}",
            marker.display()
        );
        thread::sleep(Duration::from_millis(10));
    }
    drop(child);
    assert_eq!(fs::read(new.join("settings.json")).unwrap(), settings);
    assert_eq!(snapshot(&old), before);
}

#[test]
fn list_scenes_returns_without_migrating_or_creating_user_paths() {
    let home = tempfile::tempdir().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let library = home.path().join("Library");
    let old = library.join("Application Support/Tempest");
    fs::create_dir_all(&old).unwrap();
    fs::write(old.join("settings.json"), b"{}").unwrap();
    let before = snapshot(&library);
    let output = fogbow(home.path(), temp.path())
        .arg("--list-scenes")
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(!output.stdout.is_empty());
    assert_eq!(snapshot(&library), before);
}

#[test]
fn scene_and_perf_launches_do_not_touch_user_support_or_caches() {
    let home = tempfile::tempdir().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let library = home.path().join("Library");
    for old in ["Application Support/Tempest", "Caches/Tempest"] {
        let root = library.join(old);
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("settings.json"), b"{}").unwrap();
    }
    let before = snapshot(&library);
    for scene in ["welcome", "perf-fold"] {
        // Stop just after settings and keymap load, before creating the native
        // application. The scene selection and root logic still run normally.
        let output = fogbow(home.path(), temp.path())
            .env("FOGBOW_SCENE", scene)
            .env("FOGBOW_APPEARANCE", "invalid-for-migration-test")
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("FOGBOW_APPEARANCE"),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(snapshot(&library), before, "{scene}");
    }
}

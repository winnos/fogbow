mod support;
use std::fs;
use support::TestDirectory;
use tempest_project::TrustStore;

#[test]
fn folder_untrusted_by_default() {
    let temp = TestDirectory::new();
    let store = TrustStore::load(temp.0.join("settings"));
    assert!(!store.is_trusted(&temp.0));
    assert!(
        !temp.0.join("settings").exists(),
        "reading must not persist an answer"
    );
}

#[test]
fn trust_persists_across_store_reload() {
    let temp = TestDirectory::new();
    let settings = temp.0.join("settings");
    let first = temp.0.join("Dự án thứ nhất");
    let second = temp.0.join("Dự án thứ hai");
    fs::create_dir(&first).unwrap();
    fs::create_dir(&second).unwrap();
    let mut store = TrustStore::load(&settings);
    store.trust(&first).unwrap();
    assert!(store.is_trusted(&first));
    assert!(!store.is_trusted(&second));
    let mut store = TrustStore::load(&settings);
    assert!(store.is_trusted(&first));
    store.trust(&second).unwrap();
    store.trust(&first).unwrap();
    let store = TrustStore::load(&settings);
    assert!(store.is_trusted(&first));
    assert!(store.is_trusted(&second));
}

#[cfg(unix)]
#[test]
fn symlinked_path_matches_canonical_entry() {
    let temp = TestDirectory::new();
    let folder = temp.0.join("folder");
    let alias = temp.0.join("alias");
    fs::create_dir(&folder).unwrap();
    std::os::unix::fs::symlink(&folder, &alias).unwrap();
    let settings = temp.0.join("settings");
    let mut store = TrustStore::load(&settings);
    store.trust(&alias).unwrap();
    let store = TrustStore::load(&settings);
    assert!(store.is_trusted(&folder));
    assert!(store.is_trusted(&alias));
    // Retargeting the alias does not transfer trust to a different folder.
    let other = temp.0.join("other");
    fs::create_dir(&other).unwrap();
    fs::remove_file(&alias).unwrap();
    std::os::unix::fs::symlink(&other, &alias).unwrap();
    assert!(!store.is_trusted(&alias));
}

#[test]
fn corrupt_store_file_means_untrusted_not_panic() {
    let temp = TestDirectory::new();
    for corrupt in ["{ broken", "null", r#"[true]"#, r#"["relative/folder"]"#] {
        fs::write(temp.0.join("trust.json"), corrupt).unwrap();
        let mut store = TrustStore::load(&temp.0);
        assert!(!store.is_trusted(&temp.0));
        store.trust(&temp.0).unwrap();
        assert!(TrustStore::load(&temp.0).is_trusted(&temp.0));
    }
}

#[test]
fn a_failed_persistence_does_not_grant_trust_and_files_cannot_be_trusted() {
    let temp = TestDirectory::new();
    let settings = temp.0.join("settings");
    fs::create_dir(&settings).unwrap();
    fs::create_dir(settings.join("trust.json")).unwrap();
    let mut store = TrustStore::load(&settings);
    assert!(store.trust(&temp.0).is_err());
    assert!(!store.is_trusted(&temp.0));
    let file = temp.0.join("file.ts");
    fs::write(&file, "const x = 1;").unwrap();
    assert!(store.trust(file).is_err());
}

#[test]
fn trusting_another_folder_preserves_temporarily_absent_approvals() {
    let root = TestDirectory::new();
    let absent = root.0.join("removable");
    let next = root.0.join("next");
    let store = root.0.join("store");
    fs::create_dir(&absent).unwrap();
    fs::create_dir(&next).unwrap();
    TrustStore::load(&store).trust(&absent).unwrap();
    fs::remove_dir(&absent).unwrap();
    TrustStore::load(&store).trust(&next).unwrap();
    fs::create_dir(&absent).unwrap();
    let loaded = TrustStore::load(&store);
    assert!(loaded.is_trusted(&absent));
    assert!(loaded.is_trusted(&next));
}

#[test]
fn concurrent_trust_writers_merge_under_a_lock() {
    let root = TestDirectory::new();
    let store = root.0.join("store");
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));
    let handles: Vec<_> = (0..8)
        .map(|i| {
            let folder = root.0.join(format!("project-{i}"));
            fs::create_dir(&folder).unwrap();
            let store = store.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                let mut trust = TrustStore::load(store);
                barrier.wait();
                trust.trust(folder).unwrap();
            })
        })
        .collect();
    for handle in handles {
        handle.join().unwrap();
    }
    let loaded = TrustStore::load(&store);
    for i in 0..8 {
        assert!(
            loaded.is_trusted(root.0.join(format!("project-{i}"))),
            "lost writer {i}"
        );
    }
}

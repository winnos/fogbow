use std::{fs, io};

use tempest_plugins::{ManifestError, PluginId, Source};

use crate::support::{PluginDirs, plugin_manifest, write_manifest};

#[test]
fn discovery_reports_user_and_bundled_sources() {
    let dirs = PluginDirs::new();
    let bundled = dirs.plugin(Source::Bundled, "tempest.display");
    let user = dirs.plugin(Source::User, "acme.hello");

    let store = dirs.store();
    assert_eq!(store.engine().as_str(), "0.1.0");
    assert_eq!(store.plugins_dir().join("installed"), dirs.installed());
    let registry = store.discover();
    let plugins: Vec<_> = registry
        .plugins()
        .iter()
        .map(|plugin| (plugin.manifest.id.as_str(), plugin.source, &plugin.root))
        .collect();
    assert_eq!(
        plugins,
        [
            ("acme.hello", Source::User, &user),
            ("tempest.display", Source::Bundled, &bundled)
        ]
    );
    assert!(registry.errors().is_empty());
    assert!(!store.plugins_dir().join("state.lock").exists());
}

#[cfg(unix)]
fn assert_unreadable_source_is_reported(source: Source) {
    use std::os::unix::fs::PermissionsExt;

    if unsafe { libc::geteuid() } == 0 {
        return; // Root can read a mode-000 directory.
    }
    let dirs = PluginDirs::new();
    let user = dirs.plugin(Source::User, "acme.hello");
    let bundled = dirs.plugin(Source::Bundled, "tempest.display");
    let (unreadable, readable) = match source {
        Source::User => (dirs.installed(), bundled),
        Source::Bundled => (dirs.bundled(), user),
    };
    let permissions = fs::metadata(&unreadable).unwrap().permissions();
    fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o000)).unwrap();
    let registry = dirs.store().discover();
    fs::set_permissions(&unreadable, permissions).unwrap();

    let [plugin] = registry.plugins() else {
        panic!("expected the plugin from the readable source");
    };
    assert_eq!(plugin.root, readable);
    assert_permission_denied(&registry, source, &unreadable);
}

#[cfg(unix)]
fn assert_permission_denied(
    registry: &tempest_plugins::Registry,
    source: Source,
    path: &std::path::Path,
) {
    let [error] = registry.errors() else {
        panic!(
            "expected one discovery error for {path:?}, got {:?}",
            registry.errors()
        );
    };
    assert_eq!(error.source, source);
    assert_eq!(error.directory, path);
    assert_eq!(
        error.errors,
        [ManifestError::Unreadable(io::ErrorKind::PermissionDenied)]
    );
}

#[cfg(unix)]
#[test]
fn unreadable_user_root_is_reported() {
    assert_unreadable_source_is_reported(Source::User);
}

#[cfg(unix)]
#[test]
fn unreadable_bundled_root_is_reported() {
    assert_unreadable_source_is_reported(Source::Bundled);
}

#[cfg(unix)]
#[test]
fn unreadable_entry_is_reported() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    if unsafe { libc::geteuid() } == 0 {
        return; // Root can traverse a mode-000 directory.
    }
    let dirs = PluginDirs::new();
    let readable = dirs.plugin(Source::User, "acme.good");
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("plugin");
    fs::create_dir(&target).unwrap();
    let link = dirs.installed().join("acme.link");
    symlink(&target, &link).unwrap();
    let permissions = fs::metadata(outside.path()).unwrap().permissions();
    fs::set_permissions(outside.path(), fs::Permissions::from_mode(0o000)).unwrap();
    let registry = dirs.store().discover();
    fs::set_permissions(outside.path(), permissions).unwrap();

    let [plugin] = registry.plugins() else {
        panic!("expected the readable sibling plugin");
    };
    assert_eq!(plugin.root, readable);
    assert_permission_denied(&registry, Source::User, &link);
}

#[test]
fn one_invalid_plugin_does_not_hide_its_siblings() {
    let dirs = PluginDirs::new();
    dirs.plugin(Source::User, "acme.good");
    let bad = dirs.installed().join("acme.bad");
    fs::create_dir(&bad).unwrap();

    let registry = dirs.store().discover();
    assert_eq!(registry.plugins().len(), 1);
    assert!(
        registry
            .get(&PluginId::parse("acme.good").unwrap())
            .is_some()
    );
    let [error] = registry.errors() else {
        panic!("expected one discovery error");
    };
    assert_eq!(error.source, Source::User);
    assert_eq!(error.directory, bad);
    assert_eq!(
        error.errors,
        [ManifestError::Unreadable(io::ErrorKind::NotFound)]
    );
}

#[test]
fn directory_name_must_equal_the_id() {
    let dirs = PluginDirs::new();
    let root = dirs.plugin(Source::User, "acme.directory");
    write_manifest(&root, &plugin_manifest("acme.other"));

    let registry = dirs.store().discover();
    assert!(registry.plugins().is_empty());
    assert_eq!(registry.errors()[0].directory, root);
    assert_eq!(registry.errors()[0].errors, [ManifestError::IdMismatch]);
}

#[test]
fn user_copy_of_a_bundled_id_is_rejected_as_duplicate() {
    let dirs = PluginDirs::new();
    for text in ["acme.shared", "tempest.shared"] {
        let bundled = dirs.plugin(Source::Bundled, text);
        let user = dirs.plugin(Source::User, text);

        let registry = dirs.store().discover();
        let plugin = registry.get(&PluginId::parse(text).unwrap()).unwrap();
        assert_eq!(plugin.source, Source::Bundled);
        assert_eq!(plugin.root, bundled);
        let error = registry
            .errors()
            .iter()
            .find(|error| error.directory == user)
            .unwrap();
        assert_eq!(error.source, Source::User);
        assert!(error.errors.contains(&ManifestError::DuplicateId));
        assert!(!error.errors.contains(&ManifestError::IdMismatch));
    }
}

#[test]
fn dot_directories_and_plain_files_are_ignored() {
    let dirs = PluginDirs::new();
    dirs.plugin(Source::User, ".hidden");
    fs::write(dirs.installed().join("acme.file"), b"plain file").unwrap();

    let registry = dirs.store().discover();
    assert!(registry.plugins().is_empty());
    assert!(registry.errors().is_empty());
}

#[cfg(unix)]
#[test]
fn symlinked_plugin_directory_is_followed() {
    let dirs = PluginDirs::new();
    let target = crate::support::plugin_dir(&plugin_manifest("acme.link"));
    fs::create_dir(dirs.store().plugins_dir()).unwrap();
    fs::create_dir(dirs.installed()).unwrap();
    let link = dirs.installed().join("acme.link");
    std::os::unix::fs::symlink(target.path(), &link).unwrap();

    let registry = dirs.store().discover();
    let plugin = registry
        .get(&PluginId::parse("acme.link").unwrap())
        .unwrap();
    assert_eq!(plugin.root, link);
    assert!(registry.errors().is_empty());
}

#[cfg(unix)]
#[test]
fn interior_symlink_escaping_the_plugin_is_rejected() {
    let dirs = PluginDirs::new();
    let root = dirs.plugin(Source::User, "acme.link");
    let outside = tempfile::NamedTempFile::new().unwrap();
    std::os::unix::fs::symlink(outside.path(), root.join("external-theme.json")).unwrap();
    let mut manifest = plugin_manifest("acme.link");
    manifest["contributes"] = serde_json::json!({
        "themes": [{ "id": "external", "label": "External", "path": "external-theme.json" }]
    });
    write_manifest(&root, &manifest);

    let registry = dirs.store().discover();
    assert!(registry.plugins().is_empty());
    assert_eq!(registry.errors()[0].directory, root);
    assert_eq!(
        registry.errors()[0].errors,
        [ManifestError::PathOutsidePlugin {
            path: "external-theme.json".into()
        }]
    );
}

#[test]
fn missing_directories_yield_an_empty_registry() {
    let dirs = PluginDirs::new();
    let store = dirs.store();
    let registry = store.discover();
    assert!(registry.plugins().is_empty());
    assert!(registry.errors().is_empty());
    assert!(!store.plugins_dir().exists());
    assert!(!dirs.bundled().exists());
}

#[test]
fn discovery_sweeps_staging_leftovers() {
    let dirs = PluginDirs::new();
    let store = dirs.store();
    let lock_path = store.plugins_dir().join("state.lock");
    let staging = store.plugins_dir().join(".staging");
    let leftover = staging.join("leftover");
    fs::create_dir_all(&leftover).unwrap();
    fs::write(leftover.join("data"), b"staged content").unwrap();

    store.discover();
    assert!(leftover.is_dir());
    assert!(!lock_path.exists());

    let lock = fs::File::create(&lock_path).unwrap();
    lock.lock().unwrap();
    store.discover();
    assert!(leftover.is_dir());
    drop(lock);

    store.discover();
    assert!(staging.is_dir());
    assert!(!leftover.exists());
    assert!(lock_path.is_file());
}

#[cfg(unix)]
#[test]
fn staging_sweep_does_not_follow_a_symlinked_staging_directory() {
    let dirs = PluginDirs::new();
    let store = dirs.store();
    let outside = tempfile::tempdir().unwrap();
    let victim = outside.path().join("victim");
    fs::create_dir(&victim).unwrap();
    fs::write(victim.join("data"), b"outside the store").unwrap();
    fs::create_dir_all(store.plugins_dir()).unwrap();
    // The sweep only runs once the lock file exists.
    fs::File::create(store.plugins_dir().join("state.lock")).unwrap();
    std::os::unix::fs::symlink(outside.path(), store.plugins_dir().join(".staging")).unwrap();

    store.discover();
    assert_eq!(fs::read(victim.join("data")).unwrap(), b"outside the store");
}

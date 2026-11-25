use std::fs;

use serde_json::{Value, json};
use tempest_plugins::{Enablement, PluginId, Source, StoreError};

use crate::support::{PluginDirs, plugin_manifest, write_manifest};

const USER: &str = "acme.hello";
const BUNDLED: &str = "tempest.display";

fn enablement(dirs: &PluginDirs, id: &str) -> Enablement {
    dirs.store()
        .discover()
        .get(&PluginId::parse(id).unwrap())
        .unwrap()
        .enablement
}

fn write_state(dirs: &PluginDirs, state: &Value) {
    fs::write(
        dirs.store().plugins_dir().join("state.json"),
        serde_json::to_vec(state).unwrap(),
    )
    .unwrap();
}

fn read_state(dirs: &PluginDirs) -> Value {
    let bytes = fs::read(dirs.store().plugins_dir().join("state.json")).unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

#[test]
fn user_plugins_default_to_disabled_and_bundled_to_enabled() {
    let dirs = PluginDirs::new();
    dirs.plugin(Source::User, USER);
    dirs.plugin(Source::Bundled, BUNDLED);

    assert_eq!(enablement(&dirs, USER), Enablement::Disabled);
    assert_eq!(enablement(&dirs, BUNDLED), Enablement::Enabled);
}

#[test]
fn enable_and_disable_persist_across_stores() {
    let dirs = PluginDirs::new();
    dirs.plugin(Source::User, USER);
    write_state(
        &dirs,
        &json!({"version": 1, "plugins": {
            USER: {"granted": ["notifications", "unknown"]},
            BUNDLED: {"enabled": false, "crashDisabled": "1.0.0"}
        }}),
    );
    let before = read_state(&dirs);
    let id = PluginId::parse(USER).unwrap();

    dirs.store().enable(&id).unwrap();
    assert_eq!(enablement(&dirs, USER), Enablement::Enabled);
    dirs.store().disable(&id).unwrap();
    assert_eq!(enablement(&dirs, USER), Enablement::Disabled);
    let after = read_state(&dirs);
    assert_eq!(after["version"], 1);
    assert_eq!(after["plugins"][USER]["enabled"], false);
    assert_eq!(
        after["plugins"][USER]["granted"],
        before["plugins"][USER]["granted"]
    );
    assert_eq!(after["plugins"][BUNDLED], before["plugins"][BUNDLED]);
}

#[test]
fn bundled_plugin_can_be_disabled() {
    let dirs = PluginDirs::new();
    dirs.plugin(Source::Bundled, BUNDLED);
    dirs.store()
        .disable(&PluginId::parse(BUNDLED).unwrap())
        .unwrap();

    assert_eq!(enablement(&dirs, BUNDLED), Enablement::Disabled);
}

#[test]
fn uninstalling_a_bundled_plugin_is_refused() {
    let dirs = PluginDirs::new();
    let bundled = dirs.plugin(Source::Bundled, BUNDLED);
    let user = dirs.plugin(Source::User, BUNDLED);
    let id = PluginId::parse(BUNDLED).unwrap();

    assert!(matches!(
        dirs.store().uninstall(&id),
        Err(StoreError::BundledNotUninstallable)
    ));
    assert!(bundled.is_dir());
    assert!(user.is_dir());
    assert_eq!(enablement(&dirs, BUNDLED), Enablement::Enabled);
}

#[test]
fn uninstall_removes_a_user_plugin_and_its_state() {
    let dirs = PluginDirs::new();
    let installed = dirs.plugin(Source::User, USER);
    write_state(
        &dirs,
        &json!({"version": 1, "plugins": {
            USER: {"enabled": true, "granted": ["notifications"], "crashDisabled": "1.0.0"},
            BUNDLED: {"enabled": false}
        }}),
    );
    let id = PluginId::parse(USER).unwrap();

    dirs.store().uninstall(&id).unwrap();
    assert!(!installed.exists());
    assert!(dirs.store().discover().get(&id).is_none());
    assert_eq!(
        read_state(&dirs),
        json!({"version": 1, "plugins": {BUNDLED: {"enabled": false}}})
    );
}

#[test]
fn uninstall_succeeds_over_a_leftover_staging_entry() {
    let dirs = PluginDirs::new();
    let installed = dirs.plugin(Source::User, USER);
    let store = dirs.store();
    let staging = store.plugins_dir().join(".staging");
    let leftover = staging.join(USER);
    fs::create_dir_all(&leftover).unwrap();
    fs::write(leftover.join("data"), b"older uninstall").unwrap();

    store.uninstall(&PluginId::parse(USER).unwrap()).unwrap();
    assert!(!installed.exists());
    assert_eq!(fs::read(leftover.join("data")).unwrap(), b"older uninstall");
    assert_eq!(fs::read_dir(staging).unwrap().count(), 1);
    assert!(store.discover().plugins().is_empty());
    assert!(!leftover.exists());
}

#[test]
fn uninstall_keeps_the_plugin_if_the_state_write_fails() {
    let dirs = PluginDirs::new();
    let installed = dirs.plugin(Source::User, USER);
    let store = dirs.store();
    fs::create_dir(store.plugins_dir().join("state.json")).unwrap();
    let id = PluginId::parse(USER).unwrap();

    assert!(matches!(store.uninstall(&id), Err(StoreError::Io(_))));
    assert!(installed.is_dir());
    assert_eq!(enablement(&dirs, USER), Enablement::Disabled);
}

#[cfg(unix)]
#[test]
fn uninstalling_a_symlinked_plugin_preserves_the_target() {
    let dirs = PluginDirs::new();
    let target = crate::support::plugin_dir(&plugin_manifest(USER));
    let link = dirs.installed().join(USER);
    fs::create_dir_all(dirs.installed()).unwrap();
    std::os::unix::fs::symlink(target.path(), &link).unwrap();

    dirs.store()
        .uninstall(&PluginId::parse(USER).unwrap())
        .unwrap();
    assert!(link.symlink_metadata().is_err());
    assert!(target.path().join(tempest_plugins::MANIFEST_FILE).is_file());
}

#[test]
fn enabling_an_unknown_plugin_is_an_error() {
    let dirs = PluginDirs::new();
    let store = dirs.store();
    let id = PluginId::parse(USER).unwrap();
    assert!(matches!(store.enable(&id), Err(StoreError::UnknownPlugin)));
    assert!(matches!(store.disable(&id), Err(StoreError::UnknownPlugin)));
    assert!(matches!(
        store.uninstall(&id),
        Err(StoreError::UnknownPlugin)
    ));
    assert!(!store.plugins_dir().join("state.json").exists());
}

#[test]
fn corrupt_state_falls_back_to_defaults() {
    let dirs = PluginDirs::new();
    dirs.plugin(Source::User, USER);
    dirs.plugin(Source::Bundled, BUNDLED);
    let path = dirs.store().plugins_dir().join("state.json");
    for corrupt in [
        "{",
        r#"{"version":1,"plugins":{"acme.hello":[true,null,null]}}"#,
    ] {
        fs::write(&path, corrupt).unwrap();
        assert_eq!(enablement(&dirs, USER), Enablement::Disabled);
        assert_eq!(enablement(&dirs, BUNDLED), Enablement::Enabled);
    }
}

#[test]
fn unknown_state_version_falls_back_to_defaults() {
    let dirs = PluginDirs::new();
    dirs.plugin(Source::User, USER);
    dirs.plugin(Source::Bundled, BUNDLED);
    write_state(
        &dirs,
        &json!({"version": 2, "plugins": {
            USER: {"enabled": true},
            BUNDLED: {"enabled": false}
        }}),
    );

    assert_eq!(enablement(&dirs, USER), Enablement::Disabled);
    assert_eq!(enablement(&dirs, BUNDLED), Enablement::Enabled);
}

fn assert_state_is_preserved_before_write(original: &[u8]) {
    let dirs = PluginDirs::new();
    dirs.plugin(Source::User, USER);
    let store = dirs.store();
    let path = store.plugins_dir().join("state.json");
    let existing = store.plugins_dir().join("state.json.unreadable-1");
    let aside = store.plugins_dir().join("state.json.unreadable-2");
    fs::write(&path, original).unwrap();
    fs::write(&existing, b"previous state").unwrap();

    assert_eq!(enablement(&dirs, USER), Enablement::Disabled);
    assert_eq!(fs::read(&path).unwrap(), original);
    assert!(!aside.exists());

    let id = PluginId::parse(USER).unwrap();
    store.enable(&id).unwrap();
    assert_eq!(enablement(&dirs, USER), Enablement::Enabled);
    assert_eq!(
        read_state(&dirs),
        json!({"version": 1, "plugins": {USER: {"enabled": true}}})
    );
    assert_eq!(fs::read(&existing).unwrap(), b"previous state");
    assert_eq!(
        fs::read(&aside).expect("state write must preserve the original bytes in a new sibling"),
        original
    );
}

#[test]
fn preserves_corrupt_state_before_write() {
    assert_state_is_preserved_before_write(b"{\xff\n");
}

#[test]
fn preserves_unknown_state_version_before_write() {
    assert_state_is_preserved_before_write(
        br#"{ "version": 2, "plugins": {"acme.hello": {"enabled": true, "granted": ["notifications"]}} }"#,
    );
}

#[test]
fn crash_flag_is_read_from_state_and_cleared_by_enable_disable_or_a_new_version() {
    let dirs = PluginDirs::new();
    let installed = dirs.plugin(Source::User, USER);
    let store = dirs.store();
    let id = PluginId::parse(USER).unwrap();
    let crashed = json!({"version": 1, "plugins": {
        USER: {"enabled": true, "crashDisabled": "1.0.0"}
    }});
    write_state(&dirs, &crashed);
    assert_eq!(enablement(&dirs, USER), Enablement::CrashDisabled);

    store.enable(&id).unwrap();
    assert_eq!(enablement(&dirs, USER), Enablement::Enabled);
    assert!(
        !read_state(&dirs)["plugins"][USER]
            .as_object()
            .unwrap()
            .contains_key("crashDisabled")
    );

    write_state(&dirs, &crashed);
    store.disable(&id).unwrap();
    assert_eq!(enablement(&dirs, USER), Enablement::Disabled);
    assert!(
        !read_state(&dirs)["plugins"][USER]
            .as_object()
            .unwrap()
            .contains_key("crashDisabled")
    );

    write_state(&dirs, &crashed);
    let mut newer = plugin_manifest(USER);
    newer["version"] = json!("1.0.1");
    write_manifest(&installed, &newer);
    assert_eq!(enablement(&dirs, USER), Enablement::Enabled);
}

#[cfg(unix)]
#[test]
fn uninstall_refuses_a_symlinked_staging_directory() {
    let dirs = PluginDirs::new();
    let installed = dirs.plugin(Source::User, USER);
    let store = dirs.store();
    let outside = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), store.plugins_dir().join(".staging")).unwrap();

    assert!(matches!(
        store.uninstall(&PluginId::parse(USER).unwrap()),
        Err(StoreError::Io(_))
    ));
    assert!(installed.join(tempest_plugins::MANIFEST_FILE).is_file());
    assert!(fs::read_dir(outside.path()).unwrap().next().is_none());
}

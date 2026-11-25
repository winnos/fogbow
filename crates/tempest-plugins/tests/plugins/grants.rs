use std::{collections::BTreeSet, fs, path::Path};

use serde_json::json;
use tempest_plugins::{Capability, Enablement, PluginId, Source, StoreError};

use crate::support::{PluginDirs, plugin_manifest, write_manifest};

const USER: &str = "acme.hello";
const BUNDLED: &str = "tempest.display";
const NOTIFICATIONS: Capability = Capability::Notifications;

fn declare_notifications(root: &Path, id: &str) {
    let mut manifest = plugin_manifest(id);
    manifest["capabilities"] = json!(["notifications"]);
    write_manifest(root, &manifest);
}

fn effective_grants(dirs: &PluginDirs, id: &str) -> BTreeSet<Capability> {
    let registry = dirs.store().discover();
    registry
        .get(&PluginId::parse(id).unwrap())
        .unwrap()
        .granted
        .clone()
}

#[test]
fn user_plugin_has_no_grants_by_default() {
    let dirs = PluginDirs::new();
    declare_notifications(&dirs.plugin(Source::User, USER), USER);
    assert!(effective_grants(&dirs, USER).is_empty());
}

#[test]
fn bundled_plugin_defaults_to_its_declared_capabilities() {
    let dirs = PluginDirs::new();
    declare_notifications(&dirs.plugin(Source::Bundled, BUNDLED), BUNDLED);
    assert_eq!(effective_grants(&dirs, BUNDLED), [NOTIFICATIONS].into());

    let id = PluginId::parse(BUNDLED).unwrap();
    dirs.store().disable(&id).unwrap();
    assert_eq!(effective_grants(&dirs, BUNDLED), [NOTIFICATIONS].into());
}

#[test]
fn stored_empty_grant_overrides_the_bundled_default() {
    let dirs = PluginDirs::new();
    declare_notifications(&dirs.plugin(Source::Bundled, BUNDLED), BUNDLED);
    let id = PluginId::parse(BUNDLED).unwrap();
    dirs.store().revoke(&id, &[NOTIFICATIONS]).unwrap();
    assert!(effective_grants(&dirs, BUNDLED).is_empty());

    dirs.store().enable(&id).unwrap();
    assert!(effective_grants(&dirs, BUNDLED).is_empty());
}

#[test]
fn grant_and_revoke_persist_across_stores() {
    let dirs = PluginDirs::new();
    declare_notifications(&dirs.plugin(Source::User, USER), USER);
    let id = PluginId::parse(USER).unwrap();

    dirs.store().grant(&id, &[NOTIFICATIONS]).unwrap();
    assert_eq!(effective_grants(&dirs, USER), [NOTIFICATIONS].into());
    dirs.store().revoke(&id, &[NOTIFICATIONS]).unwrap();
    assert!(effective_grants(&dirs, USER).is_empty());
}

#[test]
fn grants_are_clipped_to_the_declared_set() {
    let dirs = PluginDirs::new();
    let installed = dirs.plugin(Source::User, USER);
    let id = PluginId::parse(USER).unwrap();

    dirs.store().grant(&id, &[NOTIFICATIONS]).unwrap();
    assert!(effective_grants(&dirs, USER).is_empty());
    declare_notifications(&installed, USER);
    assert_eq!(effective_grants(&dirs, USER), [NOTIFICATIONS].into());
}

#[test]
fn grant_does_not_enable_and_enable_does_not_grant() {
    let dirs = PluginDirs::new();
    declare_notifications(&dirs.plugin(Source::User, USER), USER);
    let store = dirs.store();
    let id = PluginId::parse(USER).unwrap();

    store.enable(&id).unwrap();
    let registry = store.discover();
    let plugin = registry.get(&id).unwrap();
    assert_eq!(plugin.enablement, Enablement::Enabled);
    assert!(plugin.granted.is_empty());

    store.disable(&id).unwrap();
    store.grant(&id, &[NOTIFICATIONS]).unwrap();
    let registry = store.discover();
    let plugin = registry.get(&id).unwrap();
    assert_eq!(plugin.enablement, Enablement::Disabled);
    assert_eq!(plugin.granted, [NOTIFICATIONS].into());
}

#[test]
fn uninstall_deletes_grants() {
    let dirs = PluginDirs::new();
    declare_notifications(&dirs.plugin(Source::User, USER), USER);
    let id = PluginId::parse(USER).unwrap();
    dirs.store().grant(&id, &[NOTIFICATIONS]).unwrap();
    assert_eq!(effective_grants(&dirs, USER), [NOTIFICATIONS].into());

    dirs.store().uninstall(&id).unwrap();
    declare_notifications(&dirs.plugin(Source::User, USER), USER);
    assert!(effective_grants(&dirs, USER).is_empty());
}

#[test]
fn unknown_stored_capabilities_are_ignored() {
    let dirs = PluginDirs::new();
    declare_notifications(&dirs.plugin(Source::User, USER), USER);
    declare_notifications(&dirs.plugin(Source::Bundled, BUNDLED), BUNDLED);
    let state = json!({"version": 1, "plugins": {
        USER: {"granted": ["notifications", "unknown"]},
        BUNDLED: {"granted": ["unknown"]}
    }});
    fs::write(
        dirs.store().plugins_dir().join("state.json"),
        serde_json::to_vec(&state).unwrap(),
    )
    .unwrap();

    assert_eq!(effective_grants(&dirs, USER), [NOTIFICATIONS].into());
    assert!(effective_grants(&dirs, BUNDLED).is_empty());
}

#[test]
fn grants_require_a_known_plugin() {
    let dirs = PluginDirs::new();
    let store = dirs.store();
    let id = PluginId::parse(USER).unwrap();
    assert!(matches!(
        store.grant(&id, &[NOTIFICATIONS]),
        Err(StoreError::UnknownPlugin)
    ));
    assert!(matches!(
        store.revoke(&id, &[NOTIFICATIONS]),
        Err(StoreError::UnknownPlugin)
    ));
    assert!(!store.plugins_dir().join("state.json").exists());
}

use std::{fs, path::Path};

use fogbow_plugins::{
    ArchiveLimits, InstallError, MANIFEST_FILE, Manifest, ManifestError, Source, Version,
};
use serde_json::json;

use crate::{
    archive::fixtures,
    support::{PluginDirs, plugin_dir, plugin_manifest, write_manifest},
};

const LEGACY_MANIFEST: &str = "tempest-plugin.json";
const ID: &str = "acme.compat";

fn load(root: &Path, source: Source) -> Result<Manifest, Vec<ManifestError>> {
    Manifest::load(root, source, &Version::parse("0.1.0").unwrap())
}

#[test]
fn legacy_manifest_name_loads_through_discovery() {
    let dirs = PluginDirs::new();
    dirs.plugin(Source::User, ID);
    let root = dirs.installed().join(ID);
    fs::rename(root.join(MANIFEST_FILE), root.join(LEGACY_MANIFEST)).unwrap();
    assert_eq!(
        dirs.store().discover().plugins()[0].manifest.id.as_str(),
        ID
    );
}

#[test]
fn legacy_engine_key_loads_and_current_key_takes_precedence() {
    let mut manifest = plugin_manifest(ID);
    manifest["engines"] = json!({"tempest": "^0.1.0"});
    let dir = plugin_dir(&manifest);
    assert_eq!(load(dir.path(), Source::User).unwrap().engine, "^0.1.0");

    manifest["engines"]["fogbow"] = json!(">=0.1.0");
    write_manifest(dir.path(), &manifest);
    assert_eq!(load(dir.path(), Source::User).unwrap().engine, ">=0.1.0");

    manifest["engines"]["tempest"] = json!(3);
    write_manifest(dir.path(), &manifest);
    assert_eq!(load(dir.path(), Source::User).unwrap().engine, ">=0.1.0");

    manifest["engines"] = json!({"fogbow": null, "tempest": "^0.1.0"});
    write_manifest(dir.path(), &manifest);
    assert!(matches!(
        load(dir.path(), Source::User).unwrap_err().as_slice(),
        [ManifestError::Parse { .. }]
    ));
}

#[test]
fn both_manifests_present_prefers_the_current_file() {
    let dir = plugin_dir(&plugin_manifest(ID));
    fs::write(
        dir.path().join(LEGACY_MANIFEST),
        serde_json::to_vec(&plugin_manifest("acme.other")).unwrap(),
    )
    .unwrap();
    assert_eq!(load(dir.path(), Source::User).unwrap().id.as_str(), ID);
    fs::write(dir.path().join(MANIFEST_FILE), "{").unwrap();
    assert!(matches!(
        load(dir.path(), Source::User).unwrap_err().as_slice(),
        [ManifestError::Parse { .. }]
    ));
}

#[test]
fn legacy_publisher_is_reserved_for_bundled_plugins() {
    let dir = plugin_dir(&plugin_manifest("tempest.compat"));
    assert_eq!(
        load(dir.path(), Source::User).unwrap_err(),
        [ManifestError::ReservedId]
    );
    assert_eq!(
        load(dir.path(), Source::Bundled).unwrap().id.as_str(),
        "tempest.compat"
    );
}

#[test]
fn legacy_manifest_archive_installs_and_rejects_case_collisions() {
    let dirs = PluginDirs::new();
    let mut manifest = plugin_manifest(ID);
    manifest["engines"] = json!({"tempest": "^0.1.0"});
    let bytes = serde_json::to_vec(&manifest).unwrap();
    let archive = |collision| {
        let mut tar = tar::Builder::new(Vec::new());
        fixtures::regular(&mut tar, LEGACY_MANIFEST, 0o644, &bytes);
        if collision {
            fixtures::regular(&mut tar, "TEMPEST-PLUGIN.JSON", 0o644, &bytes);
        }
        fixtures::compress(&tar.into_inner().unwrap())
    };
    let store = dirs.store();
    let limits = ArchiveLimits::default();
    assert!(matches!(
        store.install_archive(archive(true).path(), &limits),
        Err(InstallError::DuplicateEntry { .. })
    ));
    assert_eq!(
        store
            .install_archive(archive(false).path(), &limits)
            .unwrap()
            .as_str(),
        ID
    );
}

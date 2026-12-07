use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

use fogbow_plugins::{
    ArchiveLimits, Capability, Enablement, InstallError, MANIFEST_FILE, ManifestError, PluginId,
    Source,
};
use serde_json::{Value, json};
use tempfile::NamedTempFile;

use crate::support::{PluginDirs, plugin_manifest, write_manifest};

#[path = "../support/archive.rs"]
pub(super) mod fixtures;
use fixtures::{compress, finish, gzip_member, raw_entry, raw_header, regular};

const USER: &str = "acme.archive";

fn manifest(id: &str) -> Vec<u8> {
    let mut manifest = plugin_manifest(id);
    manifest["capabilities"] = json!(["notifications"]);
    serde_json::to_vec(&manifest).unwrap()
}

fn good_archive(id: &str) -> NamedTempFile {
    let mut tar = tar::Builder::new(Vec::new());
    regular(&mut tar, MANIFEST_FILE, 0o644, &manifest(id));
    compress(&tar.into_inner().unwrap())
}

fn raw_archive() -> Vec<u8> {
    let mut tar = Vec::new();
    raw_entry(&mut tar, MANIFEST_FILE.as_bytes(), b'0', &manifest(USER));
    tar
}

fn assert_staging_empty(dirs: &PluginDirs) {
    let staging = dirs.store().plugins_dir().join(".staging");
    assert!(fs::read_dir(staging).unwrap().next().is_none());
}

#[derive(Debug, PartialEq, Eq)]
enum Node {
    Directory,
    File(Vec<u8>),
    Symlink(PathBuf),
}

fn installed_snapshot(root: &Path) -> BTreeMap<PathBuf, Node> {
    fn collect(root: &Path, directory: &Path, tree: &mut BTreeMap<PathBuf, Node>) {
        for entry in fs::read_dir(directory).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let kind = entry.file_type().unwrap();
            let node = if kind.is_dir() {
                collect(root, &path, tree);
                Node::Directory
            } else if kind.is_symlink() {
                Node::Symlink(fs::read_link(&path).unwrap())
            } else {
                Node::File(fs::read(&path).unwrap())
            };
            tree.insert(path.strip_prefix(root).unwrap().to_path_buf(), node);
        }
    }

    let mut tree = BTreeMap::new();
    collect(root, root, &mut tree);
    tree
}

fn reject(
    dirs: &PluginDirs,
    archive: &Path,
    limits: ArchiveLimits,
    expected: impl FnOnce(&InstallError) -> bool,
) {
    dirs.plugin(Source::User, "acme.existing");
    let before = installed_snapshot(&dirs.installed());
    let error = dirs.store().install_archive(archive, &limits).unwrap_err();
    assert!(expected(&error), "unexpected error {error:?}");
    assert_eq!(installed_snapshot(&dirs.installed()), before);
    assert_staging_empty(dirs);
}

fn reject_raw(mut tar: Vec<u8>, expected: impl FnOnce(&InstallError) -> bool) {
    reject(
        &PluginDirs::new(),
        finish(&mut tar).path(),
        ArchiveLimits::default(),
        expected,
    );
}

#[test]
fn valid_archive_installs_disabled_and_ungranted() {
    let dirs = PluginDirs::new();
    let store = dirs.store();
    let archive = good_archive(USER);
    let id = store
        .install_archive(archive.path(), &ArchiveLimits::default())
        .unwrap();

    assert_eq!(id.as_str(), USER);
    assert_staging_empty(&dirs);
    assert_eq!(
        fs::read(dirs.installed().join(USER).join(MANIFEST_FILE)).unwrap(),
        manifest(USER)
    );
    let registry = store.discover();
    let plugin = registry.get(&id).unwrap();
    assert_eq!(plugin.source, Source::User);
    assert_eq!(plugin.enablement, Enablement::Disabled);
    assert_eq!(
        plugin.manifest.capabilities,
        [Capability::Notifications].into()
    );
    assert!(plugin.granted.is_empty());
}

#[test]
fn install_clears_a_stale_state_entry() {
    let dirs = PluginDirs::new();
    let store = dirs.store();
    fs::create_dir_all(store.plugins_dir()).unwrap();
    let state_file = store.plugins_dir().join("state.json");
    fs::write(&state_file, br#"{"version":1,"plugins":{"acme.archive":{"enabled":true,"granted":["notifications"],"crashDisabled":"0.9.0"},"acme.other":{"enabled":true}}}"#).unwrap();

    let id = store
        .install_archive(good_archive(USER).path(), &ArchiveLimits::default())
        .unwrap();
    let registry = store.discover();
    let plugin = registry.get(&id).unwrap();
    assert_eq!(plugin.enablement, Enablement::Disabled);
    assert!(plugin.granted.is_empty());
    let state: Value = serde_json::from_slice(&fs::read(state_file).unwrap()).unwrap();
    assert_eq!(state["plugins"], json!({"acme.other": {"enabled": true}}));
}

#[cfg(unix)]
#[test]
fn only_the_execute_bit_is_kept_from_the_mode() {
    use std::os::unix::fs::PermissionsExt;

    let dirs = PluginDirs::new();
    let mut tar = tar::Builder::new(Vec::new());
    regular(&mut tar, MANIFEST_FILE, 0o6666, &manifest(USER));
    regular(&mut tar, "bin/plugin", 0o4701, b"fake plugin");
    let archive = compress(&tar.into_inner().unwrap());
    dirs.store()
        .install_archive(archive.path(), &ArchiveLimits::default())
        .unwrap();
    let installed = dirs.installed().join(USER);
    for (path, expected) in [(MANIFEST_FILE, 0o644), ("bin/plugin", 0o755)] {
        let mode = fs::metadata(installed.join(path))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o7777, expected, "{path}");
    }
}

#[test]
fn pax_headers_and_appledouble_entries_are_skipped() {
    let dirs = PluginDirs::new();
    let mut tar = Vec::new();
    raw_entry(&mut tar, b"pax.global", b'g', b"11 uid=123\n");
    raw_entry(&mut tar, b"pax.local", b'x', b"11 uid=123\n");
    raw_entry(&mut tar, MANIFEST_FILE.as_bytes(), b'0', &manifest(USER));
    raw_entry(&mut tar, b"._fogbow-plugin.json", b'0', b"AppleDouble");
    dirs.store()
        .install_archive(finish(&mut tar).path(), &ArchiveLimits::default())
        .unwrap();
    let tree = installed_snapshot(&dirs.installed().join(USER));
    assert_eq!(
        tree,
        [(MANIFEST_FILE.into(), Node::File(manifest(USER)))].into()
    );
}

#[test]
fn dot_slash_prefixed_archive_installs() {
    let dirs = PluginDirs::new();
    let mut tar = Vec::new();
    raw_entry(&mut tar, b"./", b'5', b"");
    raw_entry(&mut tar, b"./fogbow-plugin.json", b'0', &manifest(USER));
    raw_entry(&mut tar, b"././bin/tool", b'0', b"fake plugin");
    raw_entry(&mut tar, b"./bin/", b'5', b"");
    dirs.store()
        .install_archive(finish(&mut tar).path(), &ArchiveLimits::default())
        .unwrap();
    assert_eq!(
        fs::read(dirs.installed().join(USER).join("bin/tool")).unwrap(),
        b"fake plugin"
    );
}

#[test]
fn parent_directory_entry_is_rejected() {
    let mut tar = raw_archive();
    raw_entry(&mut tar, b"../escaped", b'0', b"unsafe");
    reject_raw(
        tar,
        |error| matches!(error, InstallError::UnsafePath { path } if path == "../escaped"),
    );
}

#[test]
fn absolute_path_entry_is_rejected() {
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("escaped");
    let mut tar = raw_archive();
    raw_entry(
        &mut tar,
        target.as_os_str().as_encoded_bytes(),
        b'0',
        b"unsafe",
    );
    reject_raw(tar, |error| {
        matches!(error, InstallError::UnsafePath { .. })
    });
    assert!(!target.exists());
}

#[test]
fn non_normal_path_components_are_rejected() {
    for path in [
        b"bin/./file".as_slice(),
        b"bin/../file",
        b"bin/\xff",
        b"bin/\nfile",
    ] {
        let mut tar = raw_archive();
        raw_entry(&mut tar, path, b'0', b"unsafe");
        reject_raw(tar, |error| {
            matches!(error, InstallError::UnsafePath { .. })
        });
    }
}

#[test]
fn symlink_entry_is_rejected() {
    let mut tar = raw_archive();
    tar.extend_from_slice(&raw_header(b"link", b'2', 0, MANIFEST_FILE.as_bytes()));
    reject_raw(
        tar,
        |error| matches!(error, InstallError::UnsupportedEntry { path } if path == "link"),
    );
}

#[test]
fn hardlink_entry_is_rejected() {
    let mut tar = raw_archive();
    tar.extend_from_slice(&raw_header(b"link", b'1', 0, MANIFEST_FILE.as_bytes()));
    reject_raw(
        tar,
        |error| matches!(error, InstallError::UnsupportedEntry { path } if path == "link"),
    );
}

#[test]
fn device_and_fifo_entries_are_rejected() {
    for &kind in b"346" {
        let mut tar = raw_archive();
        raw_entry(&mut tar, b"special", kind, b"");
        reject_raw(
            tar,
            |error| matches!(error, InstallError::UnsupportedEntry { path } if path == "special"),
        );
    }
}

#[test]
fn gnu_sparse_entries_are_rejected() {
    let mut tar = raw_archive();
    raw_entry(&mut tar, b"sparse", b'S', b"");
    reject_raw(
        tar,
        |error| matches!(error, InstallError::UnsupportedEntry { path } if path == "sparse"),
    );

    let mut tar = raw_archive();
    raw_entry(&mut tar, b"pax.local", b'x', b"22 GNU.sparse.major=1\n");
    raw_entry(&mut tar, b"sparse", b'0', b"");
    reject_raw(
        tar,
        |error| matches!(error, InstallError::UnsupportedEntry { path } if path == "sparse"),
    );
}

#[test]
fn duplicate_entry_is_rejected() {
    let mut tar = raw_archive();
    raw_entry(&mut tar, MANIFEST_FILE.as_bytes(), b'0', &manifest(USER));
    reject_raw(
        tar,
        |error| matches!(error, InstallError::DuplicateEntry { path } if path == MANIFEST_FILE),
    );
}

#[test]
fn case_only_duplicate_is_rejected() {
    let mut tar = raw_archive();
    raw_entry(&mut tar, b"Fogbow-Plugin.json", b'0', &manifest(USER));
    reject_raw(
        tar,
        |error| matches!(error, InstallError::DuplicateEntry { path } if path == "Fogbow-Plugin.json"),
    );
}

#[test]
fn filesystem_alias_cannot_overwrite_an_extracted_file() {
    let dirs = PluginDirs::new();
    let composed = "é";
    let decomposed = "e\u{301}";
    let probe = tempfile::tempdir().unwrap();
    fs::write(probe.path().join(composed), b"").unwrap();

    let mut tar = raw_archive();
    raw_entry(&mut tar, composed.as_bytes(), b'0', b"first");
    raw_entry(&mut tar, decomposed.as_bytes(), b'0', b"second");
    let archive = finish(&mut tar);
    let limits = ArchiveLimits::default();
    if probe.path().join(decomposed).exists() {
        reject(
            &dirs,
            archive.path(),
            limits,
            |error| matches!(error, InstallError::DuplicateEntry { path } if path == decomposed),
        );
    } else {
        dirs.store()
            .install_archive(archive.path(), &limits)
            .unwrap();
        let root = dirs.installed().join(USER);
        assert_eq!(fs::read(root.join(composed)).unwrap(), b"first");
        assert_eq!(fs::read(root.join(decomposed)).unwrap(), b"second");
    }
}

#[test]
fn file_over_the_size_limit_is_rejected() {
    let mut tar = raw_archive();
    let size = manifest(USER).len();
    raw_entry(&mut tar, b"big", b'0', &vec![0; size + 1]);
    reject(
        &PluginDirs::new(),
        finish(&mut tar).path(),
        ArchiveLimits {
            file_bytes: size as u64,
            ..ArchiveLimits::default()
        },
        |error| matches!(error, InstallError::FileTooLarge { path } if path == "big"),
    );
}

#[test]
fn archive_over_the_total_limit_is_rejected() {
    let mut tar = raw_archive();
    raw_entry(&mut tar, b"extra", b'0', b"x");
    reject(
        &PluginDirs::new(),
        finish(&mut tar).path(),
        ArchiveLimits {
            total_bytes: manifest(USER).len() as u64,
            ..ArchiveLimits::default()
        },
        |error| matches!(error, InstallError::ArchiveTooLarge),
    );
}

#[test]
fn archive_over_the_entry_limit_is_rejected() {
    let mut tar = raw_archive();
    raw_entry(&mut tar, b"extra", b'0', b"");
    reject(
        &PluginDirs::new(),
        finish(&mut tar).path(),
        ArchiveLimits {
            entries: 1,
            ..ArchiveLimits::default()
        },
        |error| matches!(error, InstallError::TooManyEntries),
    );
}

#[test]
fn skipped_entries_count_against_the_entry_limit() {
    let mut tar = raw_archive();
    raw_entry(&mut tar, b"./", b'5', b"");
    raw_entry(&mut tar, b"._extra", b'0', b"");
    raw_entry(&mut tar, b"pax.global", b'g', b"11 uid=123\n");
    reject(
        &PluginDirs::new(),
        finish(&mut tar).path(),
        ArchiveLimits {
            entries: 3,
            ..ArchiveLimits::default()
        },
        |error| matches!(error, InstallError::TooManyEntries),
    );
}

#[test]
fn oversized_long_name_record_is_rejected() {
    let mut tar = Vec::new();
    raw_entry(
        &mut tar,
        b"././@LongLink",
        b'L',
        &vec![b'x'; 1024 * 1024 + 4096],
    );
    raw_entry(&mut tar, MANIFEST_FILE.as_bytes(), b'0', &manifest(USER));
    reject(
        &PluginDirs::new(),
        finish(&mut tar).path(),
        ArchiveLimits {
            entries: 1,
            total_bytes: 512,
            ..ArchiveLimits::default()
        },
        |error| matches!(error, InstallError::ArchiveTooLarge),
    );
}

#[test]
fn pax_size_override_is_capped() {
    let mut tar = raw_archive();
    raw_entry(&mut tar, b"pax.local", b'x', b"12 size=512\n");
    tar.extend_from_slice(&raw_header(b"payload", b'0', 0, b""));
    tar.extend_from_slice(&[0; 512]);
    reject(
        &PluginDirs::new(),
        finish(&mut tar).path(),
        ArchiveLimits {
            file_bytes: 511,
            ..ArchiveLimits::default()
        },
        |error| matches!(error, InstallError::FileTooLarge { path } if path == "payload"),
    );
}

#[test]
fn pax_path_override_is_contained() {
    let mut tar = raw_archive();
    raw_entry(&mut tar, b"pax.local", b'x', b"19 path=../escaped\n");
    raw_entry(&mut tar, b"safe", b'0', b"unsafe");
    reject_raw(
        tar,
        |error| matches!(error, InstallError::UnsafePath { path } if path == "../escaped"),
    );
}

#[test]
fn default_limits_match_the_documented_caps() {
    assert_eq!(
        ArchiveLimits::default(),
        ArchiveLimits {
            entries: 10_000,
            file_bytes: 64 * 1024 * 1024,
            total_bytes: 256 * 1024 * 1024,
        }
    );
}

#[test]
fn file_that_is_not_a_gzip_tar_is_rejected() {
    let plain = NamedTempFile::new().unwrap();
    fs::write(plain.path(), b"not gzip").unwrap();
    let mut bad_header = raw_header(b"file", b'0', 0, b"");
    bad_header[0] = b'X';
    for archive in [plain, compress(&bad_header), compress(b"")] {
        reject(
            &PluginDirs::new(),
            archive.path(),
            ArchiveLimits::default(),
            |error| matches!(error, InstallError::NotAnArchive),
        );
    }
}

#[test]
fn missing_archive_is_an_io_error() {
    let source = tempfile::tempdir().unwrap();
    reject(
        &PluginDirs::new(),
        &source.path().join("missing.tar.gz"),
        ArchiveLimits::default(),
        |error| matches!(error, InstallError::Io(error) if error.kind() == io::ErrorKind::NotFound),
    );
}

#[test]
fn later_header_parse_error_is_an_io_error() {
    let mut tar = raw_archive();
    let mut bad_header = raw_header(b"later", b'0', 0, b"");
    bad_header[0] = b'X';
    tar.extend_from_slice(&bad_header);
    reject_raw(tar, |error| matches!(error, InstallError::Io(_)));
}

#[test]
fn truncated_file_is_an_io_error() {
    let mut tar = raw_archive();
    tar.extend_from_slice(&raw_header(b"partial", b'0', 8, b""));
    tar.extend_from_slice(b"abc");
    reject(
        &PluginDirs::new(),
        compress(&tar).path(),
        ArchiveLimits::default(),
        |error| matches!(error, InstallError::Io(error) if error.kind() == io::ErrorKind::UnexpectedEof),
    );
}

#[test]
fn tar_can_span_gzip_members() {
    let dirs = PluginDirs::new();
    let mut tar = raw_archive();
    tar.extend_from_slice(&[0; 1024]);
    let mut archive = NamedTempFile::new().unwrap();
    gzip_member(&mut archive, &tar[..128]);
    gzip_member(&mut archive, &tar[128..]);
    let id = dirs
        .store()
        .install_archive(archive.path(), &ArchiveLimits::default())
        .unwrap();
    assert_eq!(id.as_str(), USER);
}

#[test]
fn corrupt_gzip_trailer_after_tar_end_is_an_io_error() {
    let archive = finish(&mut raw_archive());
    let mut bytes = fs::read(archive.path()).unwrap();
    let trailer = bytes.len() - 8;
    bytes[trailer] ^= 1;
    fs::write(archive.path(), bytes).unwrap();
    reject(
        &PluginDirs::new(),
        archive.path(),
        ArchiveLimits::default(),
        |error| matches!(error, InstallError::Io(_)),
    );
}

#[test]
fn archive_without_a_root_manifest_is_rejected() {
    let mut tar = Vec::new();
    raw_entry(
        &mut tar,
        b"nested/fogbow-plugin.json",
        b'0',
        &manifest(USER),
    );
    reject_raw(tar, |error| {
        matches!(error, InstallError::Manifest(errors)
        if errors == &[ManifestError::Unreadable(io::ErrorKind::NotFound)])
    });
}

#[test]
fn archive_with_an_invalid_manifest_is_rejected() {
    let mut tar = Vec::new();
    raw_entry(&mut tar, MANIFEST_FILE.as_bytes(), b'0', b"{");
    reject_raw(tar, |error| {
        matches!(error, InstallError::Manifest(errors)
        if matches!(errors.as_slice(), [ManifestError::Parse { .. }]))
    });
}

#[test]
fn archive_claiming_the_reserved_publisher_is_rejected() {
    let mut tar = Vec::new();
    raw_entry(
        &mut tar,
        MANIFEST_FILE.as_bytes(),
        b'0',
        &manifest("fogbow.reserved"),
    );
    reject_raw(tar, |error| {
        matches!(error, InstallError::Manifest(errors)
        if errors == &[ManifestError::ReservedId])
    });
}

#[test]
fn archive_with_a_bundled_id_is_rejected() {
    let dirs = PluginDirs::new();
    dirs.plugin(Source::Bundled, USER);
    reject(
        &dirs,
        finish(&mut raw_archive()).path(),
        ArchiveLimits::default(),
        |error| matches!(error, InstallError::BundledId(id) if id.as_str() == USER),
    );
}

#[test]
fn already_installed_id_is_rejected() {
    let dirs = PluginDirs::new();
    dirs.plugin(Source::User, USER);
    reject(
        &dirs,
        finish(&mut raw_archive()).path(),
        ArchiveLimits::default(),
        |error| matches!(error, InstallError::AlreadyInstalled(id) if id.as_str() == USER),
    );
}

#[test]
fn install_does_not_publish_if_state_cannot_be_written() {
    let dirs = PluginDirs::new();
    fs::create_dir_all(dirs.store().plugins_dir().join("state.json")).unwrap();
    reject(
        &dirs,
        good_archive(USER).path(),
        ArchiveLimits::default(),
        |error| matches!(error, InstallError::Io(_)),
    );
}

#[cfg(unix)]
#[test]
fn dangling_installed_symlink_is_rejected() {
    let dirs = PluginDirs::new();
    fs::create_dir_all(dirs.installed()).unwrap();
    std::os::unix::fs::symlink(
        dirs.installed().join("missing"),
        dirs.installed().join(USER),
    )
    .unwrap();
    reject(
        &dirs,
        finish(&mut raw_archive()).path(),
        ArchiveLimits::default(),
        |error| matches!(error, InstallError::AlreadyInstalled(id) if id.as_str() == USER),
    );
}

#[test]
fn uninstall_then_install_can_replace_an_engine_incompatible_plugin() {
    let dirs = PluginDirs::new();
    let store = dirs.store();
    let installed = dirs.plugin(Source::User, USER);
    let mut old_manifest = plugin_manifest(USER);
    old_manifest["engines"]["fogbow"] = json!("^0.0.1");
    write_manifest(&installed, &old_manifest);
    let id = PluginId::parse(USER).unwrap();
    let registry = store.discover();
    assert!(registry.get(&id).is_none());
    let [error] = registry.errors() else {
        panic!("expected one rejected plugin, got {:?}", registry.errors());
    };
    assert_eq!(error.directory, installed);
    assert_eq!(error.errors, [ManifestError::IncompatibleEngine]);

    let archive = good_archive(USER);
    let limits = ArchiveLimits::default();
    assert!(matches!(
        store.install_archive(archive.path(), &limits),
        Err(InstallError::AlreadyInstalled(existing)) if existing == id
    ));
    store.uninstall(&id).unwrap();
    assert!(!installed.exists());
    assert_eq!(store.install_archive(archive.path(), &limits).unwrap(), id);
    assert!(store.discover().get(&id).is_some());
}

#[test]
fn uninstall_then_install_again_succeeds() {
    let dirs = PluginDirs::new();
    let store = dirs.store();
    let archive = good_archive(USER);
    let limits = ArchiveLimits::default();
    let id = store.install_archive(archive.path(), &limits).unwrap();
    store.enable(&id).unwrap();
    store.grant(&id, &[Capability::Notifications]).unwrap();
    store.uninstall(&id).unwrap();

    assert_eq!(store.install_archive(archive.path(), &limits).unwrap(), id);
    assert_staging_empty(&dirs);
    let registry = store.discover();
    let plugin = registry.get(&id).unwrap();
    assert_eq!(plugin.enablement, Enablement::Disabled);
    assert!(plugin.granted.is_empty());
}

#[test]
fn file_and_directory_with_the_same_name_are_rejected() {
    for (first, second) in [
        (b"bin".as_slice(), b"bin/tool".as_slice()),
        (b"bin/tool", b"bin"),
    ] {
        let mut tar = raw_archive();
        raw_entry(&mut tar, first, b'0', b"first");
        raw_entry(&mut tar, second, b'0', b"second");
        reject_raw(tar, |error| {
            matches!(error, InstallError::DuplicateEntry { .. })
        });
    }
}

#[cfg(unix)]
#[test]
fn install_refuses_symlinked_staging_and_installed_directories() {
    for link in [".staging", "installed"] {
        let dirs = PluginDirs::new();
        let store = dirs.store();
        let outside = tempfile::tempdir().unwrap();
        fs::create_dir_all(store.plugins_dir()).unwrap();
        std::os::unix::fs::symlink(outside.path(), store.plugins_dir().join(link)).unwrap();

        let error = store
            .install_archive(good_archive(USER).path(), &ArchiveLimits::default())
            .unwrap_err();
        assert!(matches!(error, InstallError::Io(_)), "{link}: {error:?}");
        assert!(
            fs::read_dir(outside.path()).unwrap().next().is_none(),
            "{link}: install wrote through the symlink"
        );
    }
}

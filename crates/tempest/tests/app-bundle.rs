//! Verify the macOS icon and application bundle produced by the packaging scripts.
#![cfg(target_os = "macos")]

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const ICON_SIZES: [(&str, u32); 10] = [
    ("icon_16x16.png", 16),
    ("icon_16x16@2x.png", 32),
    ("icon_32x32.png", 32),
    ("icon_32x32@2x.png", 64),
    ("icon_128x128.png", 128),
    ("icon_128x128@2x.png", 256),
    ("icon_256x256.png", 256),
    ("icon_256x256@2x.png", 512),
    ("icon_512x512.png", 512),
    ("icon_512x512@2x.png", 1024),
];

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn run(command: &mut Command) -> Output {
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{command:?} failed with {}\n{}{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    output
}

fn make_icon(output_dir: &Path) {
    let root = repo();
    assert!(
        root.join("crates/tempest-ui/assets/brand/tempest-app-icon.svg")
            .is_file()
    );
    run(Command::new(root.join("scripts/make-icon.sh")).arg(output_dir));
}

fn check_iconset(dir: &Path) {
    assert_eq!(fs::read_dir(dir).unwrap().count(), ICON_SIZES.len());
    for (name, size) in ICON_SIZES {
        let png = fs::read(dir.join(name)).unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n", "{name}");
        assert_eq!(&png[12..16], b"IHDR", "{name}");
        assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()), size);
        assert_eq!(u32::from_be_bytes(png[20..24].try_into().unwrap()), size);
        assert_eq!(png[25], 6, "{name} must be RGBA");
    }
}

#[test]
fn icon_script_writes_every_macos_size() {
    let temp = tempfile::tempdir().unwrap();
    let root = repo();
    let relative_out = "relative output";
    run(Command::new(root.join("scripts/make-icon.sh"))
        .current_dir(temp.path())
        .arg(relative_out));
    let out = temp.path().join(relative_out);
    let icns = out.join("AppIcon.icns");
    let original = fs::read(&icns).unwrap();
    make_icon(&out);
    assert_eq!(fs::read(&icns).unwrap(), original);
    assert_eq!(directory_entries(&out).unwrap(), ["AppIcon.icns"]);

    let bytes = fs::read(&icns).unwrap();
    assert_eq!(&bytes[..4], b"icns");
    assert_eq!(
        u32::from_be_bytes(bytes[4..8].try_into().unwrap()) as usize,
        bytes.len()
    );
    let round_trip = temp.path().join("RoundTrip.iconset");
    run(Command::new("/usr/bin/iconutil")
        .args(["-c", "iconset", "-o"])
        .arg(&round_trip)
        .arg(icns));
    check_iconset(&round_trip);

    let protected = temp.path().join("protected.icns");
    fs::write(&protected, "keep").unwrap();
    fs::remove_file(out.join("AppIcon.icns")).unwrap();
    std::os::unix::fs::symlink(&protected, out.join("AppIcon.icns")).unwrap();
    let rejected = Command::new(root.join("scripts/make-icon.sh"))
        .arg(&out)
        .output()
        .unwrap();
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("Icon output is a symlink"));
    assert!(out.join("AppIcon.icns").is_symlink());
    assert_eq!(fs::read_to_string(protected).unwrap(), "keep");
}

#[test]
fn icon_script_is_repeatable() {
    let temp = tempfile::tempdir().unwrap();
    let first = temp.path().join("first");
    let second = temp.path().join("second");
    make_icon(&first);
    make_icon(&second);
    assert_eq!(
        fs::read(first.join("AppIcon.icns")).unwrap(),
        fs::read(second.join("AppIcon.icns")).unwrap()
    );
}

#[test]
fn brand_sources_match_the_generator() {
    run(Command::new("/usr/bin/python3")
        .arg(repo().join("scripts/make-brand.py"))
        .arg("--check"));
}

fn plist_raw(plist: &Path, key: &str) -> String {
    let output = run(Command::new("/usr/bin/plutil")
        .args(["-extract", key, "raw", "-o", "-"])
        .arg(plist));
    String::from_utf8(output.stdout).unwrap().trim().into()
}

fn assert_plist_version(plist: &Path, cargo_version: &str) {
    let version = cargo_version.split(['-', '+']).next().unwrap();
    for key in ["CFBundleShortVersionString", "CFBundleVersion"] {
        assert_eq!(plist_raw(plist, key), version, "{key}");
    }
}

#[test]
fn bundle_script_assembles_a_signed_app() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let root = repo();
    let app = temp.path().join("Tempest.app");
    fs::create_dir(&app).unwrap();
    fs::write(app.join("obsolete"), "superseded bundle").unwrap();
    let sibling = temp.path().join("keep.txt");
    fs::write(&sibling, "keep").unwrap();
    let output = run(Command::new(root.join("scripts/bundle-app.sh"))
        .args(["--binary", env!("CARGO_BIN_EXE_tempest"), "--out"])
        .arg(temp.path()));
    assert!(
        String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .last()
            .is_some_and(|line| Path::new(line) == app.canonicalize().unwrap())
    );
    assert!(!app.join("obsolete").exists());
    assert_eq!(fs::read_to_string(sibling).unwrap(), "keep");
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 2);

    let info = app.join("Contents/Info.plist");
    run(Command::new("/usr/bin/plutil").arg("-lint").arg(&info));
    for (key, expected) in [
        ("CFBundleIdentifier", "io.github.winnos.tempest"),
        ("CFBundleExecutable", "tempest"),
        ("CFBundleIconFile", "AppIcon"),
        ("NSHighResolutionCapable", "true"),
        (
            "CFBundleDocumentTypes.0.LSItemContentTypes.0",
            "public.folder",
        ),
        ("CFBundleDocumentTypes.0.CFBundleTypeName", "Folder"),
        ("CFBundleDocumentTypes.0.CFBundleTypeRole", "Editor"),
        ("CFBundleDocumentTypes.0.LSHandlerRank", "Alternate"),
    ] {
        assert_eq!(plist_raw(&info, key), expected, "{key}");
    }
    assert_plist_version(&info, env!("CARGO_PKG_VERSION"));
    let min_macos = plist_raw(&info, "LSMinimumSystemVersion");
    assert!(
        min_macos.contains('.') && min_macos.split('.').all(|part| part.parse::<u32>().is_ok())
    );
    assert_eq!(
        plist_raw(&info, "CFBundleName"),
        plist_raw(&root.join("crates/tempest/Info.plist"), "CFBundleName")
    );
    let binary = app.join("Contents/MacOS/tempest");
    let binary = fs::metadata(binary).unwrap();
    assert!(binary.is_file() && binary.permissions().mode() & 0o111 != 0);
    assert!(
        fs::read(app.join("Contents/Resources/AppIcon.icns"))
            .unwrap()
            .starts_with(b"icns")
    );
    run(Command::new("/usr/bin/codesign")
        .args(["--verify", "--strict"])
        .arg(&app));
    let signature = run(Command::new("/usr/bin/codesign").arg("-dv").arg(&app));
    assert!(String::from_utf8_lossy(&signature.stderr).contains("Signature=adhoc"));
}

fn directory_entries(path: &Path) -> Option<Vec<std::ffi::OsString>> {
    if !path.exists() {
        return None;
    }
    let mut entries: Vec<_> = fs::read_dir(path)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    entries.sort();
    Some(entries)
}

#[test]
fn bundle_defaults_use_the_cargo_target_directory() {
    use std::{env, os::unix::fs::PermissionsExt};

    let temp = tempfile::tempdir().unwrap();
    let stub = temp.path().join("cargo");
    fs::write(
        &stub,
        r#"#!/bin/bash
set -euo pipefail
case "$*" in
    'build --release -p tempest'|'build --release -p tempest --message-format=json-render-diagnostics')
        printf '%s\n' "$*" > "$TEST_CARGO_CALL"
        /usr/bin/python3 -c 'import json, sys; print(json.dumps({
            "reason": "compiler-artifact",
            "target": {"name": "tempest", "kind": ["bin"]},
            "executable": sys.argv[1],
        }))' "$TEST_BINARY"
        ;;
    'metadata --no-deps --format-version 1 --offline')
        /usr/bin/python3 -c 'import json, sys; print(json.dumps({
            "target_directory": sys.argv[1],
            "packages": [{"name": "tempest", "version": sys.argv[2]}],
        }))' "$TEST_TARGET" "$TEST_VERSION"
        ;;
    *) exit 2 ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();
    let path = env::var_os("PATH").unwrap_or_default();
    let path =
        env::join_paths(std::iter::once(temp.path().to_owned()).chain(env::split_paths(&path)))
            .unwrap();
    let target = temp.path().join("cargo target");
    let artifact = target.join("aarch64-apple-darwin/release/tempest");
    let stale = target.join("release/tempest");
    fs::create_dir_all(artifact.parent().unwrap()).unwrap();
    fs::create_dir_all(stale.parent().unwrap()).unwrap();
    fs::copy(env!("CARGO_BIN_EXE_tempest"), &artifact).unwrap();
    fs::copy("/usr/bin/true", &stale).unwrap();
    let build_call = temp.path().join("build-call");
    let release = repo().join("target/release");
    let before = directory_entries(&release);
    // A version no checked-in file carries, so the plist can only get it from Cargo metadata.
    let version = "9.8.7-beta.1";
    assert_ne!(version, env!("CARGO_PKG_VERSION"));
    run(Command::new(repo().join("scripts/bundle-app.sh"))
        .env("PATH", path)
        .env("TEST_CARGO_CALL", &build_call)
        .env("TEST_TARGET", &target)
        .env("TEST_BINARY", &artifact)
        .env("TEST_VERSION", version));
    assert_eq!(
        macho_uuids(&target.join("release/bundle/Tempest.app/Contents/MacOS/tempest")),
        macho_uuids(&artifact),
        "the bundle must contain the executable Cargo reported"
    );
    let info = target.join("release/bundle/Tempest.app/Contents/Info.plist");
    assert!(info.is_file());
    assert_plist_version(&info, version);
    assert_eq!(
        fs::read_to_string(build_call).unwrap(),
        "build --release -p tempest --message-format=json-render-diagnostics\n"
    );
    assert_eq!(directory_entries(&release), before);
}

fn macho_uuids(binary: &Path) -> Vec<String> {
    let output = run(Command::new("/usr/bin/dwarfdump").arg("--uuid").arg(binary));
    let uuids: Vec<_> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| line.split_whitespace().nth(1).unwrap().to_owned())
        .collect();
    assert!(!uuids.is_empty(), "{binary:?}");
    uuids
}

#[test]
fn bundle_restores_the_installed_app_when_publication_fails() {
    use std::{env, os::unix::fs::PermissionsExt};

    let temp = tempfile::tempdir().unwrap();
    let out = temp.path().join("out");
    let app = out.join("Tempest.app");
    fs::create_dir_all(&app).unwrap();
    fs::write(app.join("keep.txt"), "installed bundle").unwrap();
    let stub = temp.path().join("mv");
    fs::write(
        &stub,
        r#"#!/bin/bash
set -euo pipefail
case "$2" in
    */.Tempest.app.*/Tempest.app) echo 'simulated publication failure' >&2; exit 73 ;;
esac
exec /bin/mv "$@"
"#,
    )
    .unwrap();
    fs::set_permissions(stub, fs::Permissions::from_mode(0o755)).unwrap();
    let path = env::var_os("PATH").unwrap_or_default();
    let path =
        env::join_paths(std::iter::once(temp.path().to_owned()).chain(env::split_paths(&path)))
            .unwrap();
    let output = Command::new(repo().join("scripts/bundle-app.sh"))
        .args(["--binary", env!("CARGO_BIN_EXE_tempest"), "--out"])
        .arg(&out)
        .env("PATH", path)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(73), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("simulated publication failure"));
    assert_eq!(
        fs::read_to_string(app.join("keep.txt")).as_deref().ok(),
        Some("installed bundle")
    );
    assert_eq!(directory_entries(&out).unwrap(), ["Tempest.app"]);
}

#[test]
fn bundle_replaces_a_symlinked_app_without_touching_its_target() {
    let temp = tempfile::tempdir().unwrap();
    let out = temp.path().join("out");
    let elsewhere = temp.path().join("elsewhere");
    fs::create_dir(&out).unwrap();
    fs::create_dir(&elsewhere).unwrap();
    fs::write(elsewhere.join("keep.txt"), "keep").unwrap();
    let app = out.join("Tempest.app");
    std::os::unix::fs::symlink(&elsewhere, &app).unwrap();
    run(Command::new(repo().join("scripts/bundle-app.sh"))
        .args(["--binary", env!("CARGO_BIN_EXE_tempest"), "--out"])
        .arg(&out));
    assert_eq!(
        directory_entries(&elsewhere),
        Some(vec![std::ffi::OsString::from("keep.txt")])
    );
    assert_eq!(
        fs::read_to_string(elsewhere.join("keep.txt")).unwrap(),
        "keep"
    );
    let metadata = fs::symlink_metadata(&app).unwrap();
    assert!(metadata.is_dir() && !metadata.file_type().is_symlink());
    assert!(app.join("Contents/MacOS/tempest").is_file());
}

#[test]
fn bundle_recovers_the_previous_app_before_staging() {
    for installed in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let app = temp.path().join("Tempest.app");
        let previous = temp.path().join(".Tempest.app.previous");
        fs::create_dir(&previous).unwrap();
        fs::write(previous.join("keep.txt"), "previous bundle").unwrap();
        if installed {
            fs::create_dir(&app).unwrap();
            fs::write(app.join("keep.txt"), "published bundle").unwrap();
        }

        let output = Command::new(repo().join("scripts/bundle-app.sh"))
            .arg("--binary")
            .arg(temp.path().join("missing-binary"))
            .arg("--out")
            .arg(temp.path())
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("Tempest binary is not executable")
        );
        assert_eq!(
            fs::read_to_string(app.join("keep.txt")).as_deref().ok(),
            Some(if installed {
                "published bundle"
            } else {
                "previous bundle"
            })
        );
        assert_eq!(directory_entries(temp.path()).unwrap(), ["Tempest.app"]);
    }
}

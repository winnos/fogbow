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

fn check_iconset(dir: &Path, require_rgba: bool) {
    assert_eq!(fs::read_dir(dir).unwrap().count(), ICON_SIZES.len());
    for (name, size) in ICON_SIZES {
        let png = fs::read(dir.join(name)).unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n", "{name}");
        assert_eq!(&png[12..16], b"IHDR", "{name}");
        assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()), size);
        assert_eq!(u32::from_be_bytes(png[20..24].try_into().unwrap()), size);
        if require_rgba {
            assert_eq!(png[25], 6, "{name} must be RGBA");
        }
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
    check_iconset(&out.join("AppIcon.iconset"), true);
    let stale = Command::new(root.join("scripts/make-icon.sh"))
        .arg(&out)
        .output()
        .unwrap();
    assert!(!stale.status.success());
    assert!(String::from_utf8_lossy(&stale.stderr).contains("Iconset already exists"));

    let icns = out.join("AppIcon.icns");
    let bytes = fs::read(&icns).unwrap();
    assert_eq!(&bytes[..4], b"icns");
    assert_eq!(
        u32::from_be_bytes(bytes[4..8].try_into().unwrap()) as usize,
        bytes.len()
    );
    let round_trip = out.join("RoundTrip.iconset");
    run(Command::new("/usr/bin/iconutil")
        .args(["-c", "iconset", "-o"])
        .arg(&round_trip)
        .arg(icns));
    check_iconset(&round_trip, false);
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

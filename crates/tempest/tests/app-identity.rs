//! Verify the linked executable's identity, including direct CLI launches.
#[cfg(target_os = "macos")]
#[test]
fn executable_embeds_the_tempest_bundle_name() {
    let output = std::process::Command::new("/usr/bin/otool")
        .args([
            "-X",
            "-s",
            "__TEXT",
            "__info_plist",
            env!("CARGO_BIN_EXE_tempest"),
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    let dump = String::from_utf8(output.stdout).unwrap();
    let mut bytes = Vec::new();
    for line in dump.lines() {
        if !line.starts_with("0000") {
            continue;
        }
        for word in line.split_whitespace().skip(1) {
            let value = u32::from_str_radix(word, 16).unwrap();
            bytes.extend(value.to_le_bytes());
        }
    }
    let plist = String::from_utf8_lossy(&bytes);
    assert!(
        plist.contains("<key>CFBundleName</key>\n    <string>Tempest</string>"),
        "linked executable has no Tempest bundle identity: {plist}"
    );
}

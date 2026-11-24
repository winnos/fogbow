use std::{ffi::OsString, fs};

use tempest_run::{PackageManager, command_line, detect_package_manager};

#[test]
fn recognizes_each_lockfile() {
    for (lockfile, manager) in [
        ("pnpm-lock.yaml", PackageManager::Pnpm),
        ("yarn.lock", PackageManager::Yarn),
        ("bun.lock", PackageManager::Bun),
        ("bun.lockb", PackageManager::Bun),
        ("package-lock.json", PackageManager::Npm),
        ("npm-shrinkwrap.json", PackageManager::Npm),
    ] {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join(lockfile), "").unwrap();
        let detected = detect_package_manager(root.path(), root.path());
        assert_eq!(detected, manager, "{lockfile}");

        // A member's npm lockfiles must override another manager at its parent.
        if manager == PackageManager::Npm {
            fs::write(
                root.path().join("package.json"),
                r#"{"packageManager":"pnpm@9.1.0"}"#,
            )
            .unwrap();
            let member = root.path().join("child");
            fs::create_dir(&member).unwrap();
            fs::rename(root.path().join(lockfile), member.join(lockfile)).unwrap();
            assert_eq!(
                detect_package_manager(&member, root.path()),
                manager,
                "{lockfile}"
            );
        }
    }
}

#[test]
fn package_manager_field_precedes_lockfiles_and_unknown_values_fall_through() {
    let root = tempfile::tempdir().unwrap();
    let manifest = root.path().join("package.json");
    fs::write(root.path().join("yarn.lock"), "").unwrap();
    fs::write(&manifest, r#"{"packageManager":"pnpm@9.1.0"}"#).unwrap();
    assert_eq!(
        detect_package_manager(root.path(), root.path()),
        PackageManager::Pnpm
    );
    fs::write(&manifest, r#"{"packageManager":"unknown@1"}"#).unwrap();
    assert_eq!(
        detect_package_manager(root.path(), root.path()),
        PackageManager::Yarn
    );
}

#[test]
fn prefers_markers_in_the_nearest_ancestor_and_stops_at_the_project_root() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("root");
    let member = root.join("packages/member");
    fs::create_dir_all(&member).unwrap();
    assert_eq!(detect_package_manager(&member, &root), PackageManager::Npm);

    fs::write(temp.path().join("yarn.lock"), "").unwrap();
    assert_eq!(detect_package_manager(&member, &root), PackageManager::Npm);
    assert_eq!(
        detect_package_manager(temp.path(), &root),
        PackageManager::Npm
    );

    fs::write(root.join("pnpm-lock.yaml"), "").unwrap();
    assert_eq!(detect_package_manager(&member, &root), PackageManager::Pnpm);
    fs::write(member.join("bun.lock"), "").unwrap();
    assert_eq!(detect_package_manager(&member, &root), PackageManager::Bun);
}

#[test]
fn passes_script_names_as_a_single_argument_and_rejects_options() {
    for (manager, binary) in [
        (PackageManager::Npm, "npm"),
        (PackageManager::Pnpm, "pnpm"),
        (PackageManager::Yarn, "yarn"),
        (PackageManager::Bun, "bun"),
    ] {
        let (program, args) = command_line(manager, "build:all").unwrap();
        assert_eq!(program, binary);
        assert_eq!(args, [OsString::from("run"), OsString::from("build:all")]);
        let (_, args) = command_line(manager, "build all").unwrap();
        assert_eq!(args, [OsString::from("run"), OsString::from("build all")]);
        assert!(command_line(manager, "").is_none());
        assert!(command_line(manager, "--help").is_none());
    }
}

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

#[test]
fn the_package_manager_field_selects_yarn_classic_and_berry() {
    use tempest_run::{YarnFlavor, detect};
    let root = tempfile::tempdir().unwrap();
    for (value, flavor, label) in [
        ("yarn", YarnFlavor::Classic, "Yarn Classic"),
        ("yarn@1.22.19", YarnFlavor::Classic, "Yarn Classic"),
        ("yarn@v2.4.0", YarnFlavor::Berry, "Yarn Berry"),
        ("yarn@4.1.0+sha.test", YarnFlavor::Berry, "Yarn Berry"),
    ] {
        fs::write(
            root.path().join("package.json"),
            format!(r#"{{"packageManager":"{value}"}}"#),
        )
        .unwrap();
        let detected = detect(root.path(), root.path());
        assert_eq!(detected.manager, PackageManager::Yarn);
        assert_eq!(detected.yarn, Some(flavor));
        assert_eq!(detected.label(), label);
    }
}

#[test]
fn each_berry_marker_selects_berry() {
    use tempest_run::{YarnFlavor, detect};
    for marker in [".yarnrc.yml", ".pnp.cjs", ".pnp.loader.mjs"] {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("yarn.lock"), "# yarn lockfile v1").unwrap();
        fs::write(root.path().join(marker), "").unwrap();
        assert_eq!(
            detect(root.path(), root.path()).yarn,
            Some(YarnFlavor::Berry),
            "{marker}"
        );
    }
}

#[test]
fn the_yarn_lock_header_selects_the_flavor() {
    use tempest_run::{YarnFlavor, detect};
    for (header, flavor) in [
        (
            "# This file is generated by Yarn.\n__metadata:\n  version: 8\n",
            YarnFlavor::Berry,
        ),
        ("# yarn lockfile v1\n", YarnFlavor::Classic),
        ("", YarnFlavor::Classic),
    ] {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("yarn.lock"), header).unwrap();
        assert_eq!(
            detect(root.path(), root.path()).yarn,
            Some(flavor),
            "{header}"
        );
    }
}

#[test]
fn the_field_wins_over_a_conflicting_marker() {
    use tempest_run::{YarnFlavor, detect};
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("package.json"),
        r#"{"packageManager":"yarn@1.22.19"}"#,
    )
    .unwrap();
    fs::write(root.path().join(".yarnrc.yml"), "").unwrap();
    assert_eq!(
        detect(root.path(), root.path()).yarn,
        Some(YarnFlavor::Classic)
    );
}

#[test]
fn a_berry_marker_without_a_lockfile_is_checked_after_every_lockfile() {
    use tempest_run::{YarnFlavor, detect};
    let root = tempfile::tempdir().unwrap();
    let child = root.path().join("package");
    fs::create_dir(&child).unwrap();
    fs::write(child.join(".pnp.cjs"), "").unwrap();
    assert_eq!(detect(&child, root.path()).yarn, Some(YarnFlavor::Berry));
    for directory in [&child, &root.path().to_owned()] {
        let lockfile = directory.join("package-lock.json");
        fs::write(&lockfile, "").unwrap();
        assert_eq!(detect(&child, root.path()).manager, PackageManager::Npm);
        fs::remove_file(lockfile).unwrap();
    }
}

#[test]
fn a_folder_with_no_signal_defaults_to_npm() {
    use tempest_run::detect;
    let root = tempfile::tempdir().unwrap();
    let detected = detect(root.path(), root.path());
    assert_eq!(detected.manager, PackageManager::Npm);
    assert_eq!(detected.yarn, None);
    assert_eq!(detected.label(), "npm");
}

#[cfg(unix)]
#[test]
fn a_symlinked_project_root_detects_the_same_manager() {
    use tempest_run::{YarnFlavor, detect};
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("root");
    let alias = temp.path().join("alias");
    fs::create_dir_all(root.join("child")).unwrap();
    std::os::unix::fs::symlink(&root, &alias).unwrap();
    fs::write(root.join("yarn.lock"), "__metadata:\n").unwrap();
    let detected = detect(&alias.join("child"), &alias);
    assert_eq!(detected, detect(&root.join("child"), &root));
    assert_eq!(detected.yarn, Some(YarnFlavor::Berry));
}

#[test]
fn two_lockfiles_in_one_folder_resolve_in_the_documented_order() {
    let order = [
        ("pnpm-lock.yaml", PackageManager::Pnpm),
        ("yarn.lock", PackageManager::Yarn),
        ("bun.lock", PackageManager::Bun),
        ("bun.lockb", PackageManager::Bun),
        ("package-lock.json", PackageManager::Npm),
        ("npm-shrinkwrap.json", PackageManager::Npm),
    ];
    for (index, &(winner, manager)) in order.iter().enumerate() {
        for &(loser, _) in &order[index + 1..] {
            let root = tempfile::tempdir().unwrap();
            fs::write(root.path().join(loser), "").unwrap();
            fs::write(root.path().join(winner), "").unwrap();
            assert_eq!(
                detect_package_manager(root.path(), root.path()),
                manager,
                "{winner} beside {loser}"
            );
        }
    }
}

#[test]
fn each_declared_manager_wins_over_a_conflicting_lockfile() {
    use tempest_run::detect;
    for (value, lockfile, manager, label) in [
        ("npm@11.0.0", "yarn.lock", PackageManager::Npm, "npm"),
        (
            "pnpm@10.0.0",
            "package-lock.json",
            PackageManager::Pnpm,
            "pnpm",
        ),
        ("bun@1.2.0", "pnpm-lock.yaml", PackageManager::Bun, "Bun"),
        ("yarn@4.1.0", "bun.lock", PackageManager::Yarn, "Yarn Berry"),
    ] {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join(lockfile), "").unwrap();
        fs::write(
            root.path().join("package.json"),
            format!(r#"{{"packageManager":"{value}"}}"#),
        )
        .unwrap();
        let detected = detect(root.path(), root.path());
        assert_eq!(detected.manager, manager, "{value} beside {lockfile}");
        assert_eq!(detected.label(), label, "{value} beside {lockfile}");
    }
}

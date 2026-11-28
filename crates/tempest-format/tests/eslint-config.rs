use std::{fs, path::Path};

use tempest_format::{EslintConfig, eslint_config};

mod config {
    use super::*;

    #[test]
    fn flat_config_is_found_from_the_file_directory_up_to_the_package() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        fs::create_dir_all(src.join("nested")).unwrap();
        fs::write(dir.path().join("package.json"), "{}").unwrap();
        for name in ["js", "mjs", "cjs", "ts", "mts", "cts"] {
            let config = src.join(format!("eslint.config.{name}"));
            fs::write(&config, "throw Error('discovery must not run this')").unwrap();
            assert_eq!(
                eslint_config(dir.path(), Path::new("src/nested/a.js")),
                Some(EslintConfig::Flat),
                "{name}"
            );
            fs::remove_file(config).unwrap();
        }
    }

    #[test]
    fn flat_wins_over_legacy_in_the_same_directory() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("eslint.config.mjs"), "").unwrap();
        fs::write(dir.path().join(".eslintrc.json"), "{}").unwrap();
        assert_eq!(
            eslint_config(dir.path(), Path::new("a.js")),
            Some(EslintConfig::Flat)
        );
    }

    #[test]
    fn eslintrc_variants_and_package_json_eslintconfig_mean_legacy() {
        let dir = tempfile::tempdir().unwrap();
        for name in [
            ".eslintrc",
            ".eslintrc.js",
            ".eslintrc.cjs",
            ".eslintrc.yaml",
            ".eslintrc.yml",
            ".eslintrc.json",
            "package.json",
        ] {
            let path = dir.path().join(name);
            fs::write(&path, r#"{"eslintConfig":{}}"#).unwrap();
            assert_eq!(
                eslint_config(dir.path(), Path::new("a.js")),
                Some(EslintConfig::Legacy),
                "{name}"
            );
            fs::remove_file(path).unwrap();
        }
    }

    #[test]
    fn no_config_means_no_run() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("package.json"),
            r#"{"devDependencies":{"eslint":"10.14.0"}}"#,
        )
        .unwrap();
        assert_eq!(eslint_config(dir.path(), Path::new("a.js")), None);
    }

    #[test]
    fn detection_stops_at_the_project_root() {
        let parent = tempfile::tempdir().unwrap();
        fs::write(parent.path().join("eslint.config.js"), "").unwrap();
        let dir = parent.path().join("project");
        fs::create_dir(&dir).unwrap();
        assert_eq!(eslint_config(&dir, Path::new("a.js")), None);
        assert_eq!(eslint_config(&dir, &parent.path().join("a.js")), None);
    }

    #[test]
    fn a_root_flat_config_covers_a_sub_package() {
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("packages/web");
        fs::create_dir_all(&package).unwrap();
        fs::write(package.join("package.json"), "{}").unwrap();
        fs::write(dir.path().join("eslint.config.mjs"), "").unwrap();
        assert_eq!(
            eslint_config(dir.path(), &package.join("a.js")),
            Some(EslintConfig::Flat)
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_project_uses_the_canonical_boundary() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        fs::create_dir(&project).unwrap();
        fs::write(project.join("eslint.config.cjs"), "").unwrap();
        let alias = dir.path().join("alias");
        std::os::unix::fs::symlink(project, &alias).unwrap();
        assert_eq!(
            eslint_config(&alias, &alias.join("a.js")),
            Some(EslintConfig::Flat)
        );
    }
}

mod config_edges {
    use super::*;

    #[test]
    fn installed_eslint_major_controls_legacy_and_flat_precedence() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let package = root.join("packages/web");
        let installed = root.join("node_modules/eslint");
        fs::create_dir_all(&package).unwrap();
        fs::create_dir_all(&installed).unwrap();
        fs::write(root.join("eslint.config.mjs"), "throw Error('do not run')").unwrap();
        fs::write(package.join(".eslintrc.json"), "{}").unwrap();
        fs::write(root.join(".eslintrc.json"), "{}").unwrap();
        let file = package.join("a.js");
        for (version, expected) in [
            ("9.0.0", EslintConfig::Flat),
            ("10.0.0", EslintConfig::Flat),
            ("8.57.1", EslintConfig::Legacy),
        ] {
            fs::write(
                installed.join("package.json"),
                format!(r#"{{"version":"{version}"}}"#),
            )
            .unwrap();
            assert_eq!(eslint_config(root, &file), Some(expected), "{version}");
            assert_eq!(
                eslint_config(root, Path::new("a.js")),
                Some(expected),
                "{version}, same directory"
            );
        }
    }

    #[test]
    fn a_directory_named_like_a_config_is_not_a_config() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("eslint.config.js")).unwrap();
        fs::create_dir(dir.path().join(".eslintrc")).unwrap();
        assert_eq!(eslint_config(dir.path(), Path::new("a.js")), None);
    }

    #[test]
    fn a_malformed_package_json_is_not_a_legacy_config() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("package.json"), r#"{"eslintConfig": {"#).unwrap();
        assert_eq!(eslint_config(dir.path(), Path::new("a.js")), None);
    }

    #[test]
    fn a_monorepo_root_package_json_eslintconfig_covers_a_sub_package() {
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("packages/web");
        fs::create_dir_all(&package).unwrap();
        fs::write(package.join("package.json"), r#"{"name":"web"}"#).unwrap();
        fs::write(
            dir.path().join("package.json"),
            r#"{"private":true,"eslintConfig":{"root":true}}"#,
        )
        .unwrap();
        assert_eq!(
            eslint_config(dir.path(), &package.join("src/a.js")),
            Some(EslintConfig::Legacy)
        );
    }

    #[test]
    fn an_unsaved_file_in_a_missing_directory_still_finds_the_root_config() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("eslint.config.mjs"), "").unwrap();
        assert_eq!(
            eslint_config(dir.path(), Path::new("not/yet/created.ts")),
            Some(EslintConfig::Flat)
        );
    }
}

use std::path::Path;

use tempest_run::typescript::{NodeVersion, Probe, Runner, Stripping, choose, is_runnable};

const TSX: &str = "node_modules/.bin/tsx";
const TS_NODE: &str = "node_modules/.bin/ts-node";

fn version(output: &str) -> NodeVersion {
    NodeVersion::parse(output).unwrap()
}

fn probe(node: Option<&str>) -> Probe<'static> {
    Probe {
        file: Path::new("src/main.ts"),
        node: node.map(version),
        tsx: None,
        ts_node: None,
        esm_package: false,
    }
}

#[test]
fn parse_reads_node_versions_and_trailing_newlines() {
    for (output, (major, minor, patch)) in [
        ("v22.18.0", (22, 18, 0)),
        ("v23.6.1\n", (23, 6, 1)),
        ("v26.13.1", (26, 13, 1)),
    ] {
        assert_eq!(
            NodeVersion::parse(output),
            Some(NodeVersion {
                major,
                minor,
                patch
            }),
        );
    }
}

#[test]
fn parse_accepts_a_suffixed_node_version() {
    assert_eq!(version("v24.0.0-rc.1\n"), version("v24.0.0"));
}

#[test]
fn parse_rejects_incomplete_or_non_version_output() {
    for output in ["v22", "", "node: not found", "v24.0.0-", "v24.0.0\nextra"] {
        assert_eq!(NodeVersion::parse(output), None, "{output:?}");
    }
}

#[test]
fn stripping_follows_the_node_documented_version_boundaries() {
    use Stripping::{Default, Flag, Unsupported};

    // https://nodejs.org/api/typescript.html documents stripping from v22.6.0
    // and enabling it by default in v22.18.0 and v23.6.0.
    for (output, expected) in [
        ("v22.5.9", Unsupported),
        ("v22.6.0", Flag),
        ("v22.17.9", Flag),
        ("v22.18.0", Default),
        ("v22.99.0", Default),
        ("v23.0.0", Flag),
        ("v23.5.9", Flag),
        ("v23.6.0", Default),
        ("v24.0.0", Default),
        ("v26.0.0", Default),
        ("v21.9.0", Unsupported),
        ("v20.19.0", Unsupported),
    ] {
        assert_eq!(version(output).stripping(), expected, "{output}");
    }
}

#[test]
fn choose_prefers_default_node_stripping_to_local_tools() {
    let mut probe = probe(Some("v22.18.0"));
    probe.tsx = Some(Path::new(TSX));
    probe.ts_node = Some(Path::new(TS_NODE));
    let choice = choose(&probe).unwrap();
    assert_eq!(choice.runner, Runner::Node { flag: false });
    assert_eq!(choice.line, "node src/main.ts");
}

#[test]
fn choose_passes_the_strip_flag_and_explains_the_warning() {
    let choice = choose(&probe(Some("v22.6.0"))).unwrap();
    assert_eq!(choice.runner, Runner::Node { flag: true });
    assert_eq!(choice.line, "node --experimental-strip-types src/main.ts");
    assert!(choice.note.contains("experimental warning"));
}

#[test]
fn choose_prefers_tsx_to_ts_node_when_node_cannot_strip_types() {
    let mut probe = probe(Some("v20.19.0"));
    probe.tsx = Some(Path::new(TSX));
    probe.ts_node = Some(Path::new(TS_NODE));
    let choice = choose(&probe).unwrap();
    assert_eq!(choice.runner, Runner::Tsx);
    assert_eq!(choice.line, format!("{TSX} src/main.ts"));
    assert!(choice.note.contains("v20.19.0"));
}

#[test]
fn choose_uses_the_projects_ts_node_when_it_is_the_only_fallback() {
    let mut probe = probe(Some("v20.19.0"));
    probe.ts_node = Some(Path::new(TS_NODE));
    let choice = choose(&probe).unwrap();
    assert_eq!(choice.runner, Runner::TsNode);
    assert_eq!(choice.line, format!("{TS_NODE} src/main.ts"));
    assert!(!choice.note.contains("ESM loader"));
}

#[test]
fn choose_explains_the_ts_node_loader_in_an_esm_package() {
    let mut probe = probe(Some("v20.19.0"));
    probe.ts_node = Some(Path::new(TS_NODE));
    probe.esm_package = true;
    let choice = choose(&probe).unwrap();
    assert!(choice.note.contains("ts-node needs its ESM loader"));
    assert!(choice.note.contains("tsx"));
}

#[test]
fn choose_uses_the_ts_node_loader_for_esm_entry_points() {
    for (file, esm_package) in [("src/main.ts", true), ("src/main.mts", false)] {
        let mut probe = probe(Some("v20.19.0"));
        probe.file = Path::new(file);
        probe.esm_package = esm_package;
        probe.ts_node = Some(Path::new(TS_NODE));
        let choice = choose(&probe).unwrap();
        assert_eq!(
            shlex::split(&choice.line).unwrap(),
            ["node", "--loader", "ts-node/esm", file]
        );
    }
}

#[test]
fn choose_omits_node_stripping_limits_for_project_runners() {
    for (tsx, ts_node) in [(Some(TSX), None), (None, Some(TS_NODE))] {
        let mut probe = probe(Some("v20.19.0"));
        probe.tsx = tsx.map(Path::new);
        probe.ts_node = ts_node.map(Path::new);
        let note = choose(&probe).unwrap().note;
        assert!(!note.contains("enums"), "{note}");
    }
}

#[test]
fn choose_falls_back_to_tsx_when_the_node_version_is_unavailable() {
    let mut probe = probe(None);
    probe.tsx = Some(Path::new(TSX));
    let choice = choose(&probe).unwrap();
    assert_eq!(choice.runner, Runner::Tsx);
    assert_eq!(choice.line, format!("{TSX} src/main.ts"));
    assert!(choice.note.contains("No Node.js version"));
}

#[test]
fn choose_explains_the_missing_runners_and_what_to_install() {
    let message = choose(&probe(Some("v22.5.9"))).unwrap_err();
    assert!(message.contains("v22.5.9"));
    assert!(message.contains("tsx"));
    assert!(message.contains("ts-node"));
    assert!(message.contains("neither"));
    assert!(message.contains("Install"));
    assert!(
        choose(&probe(None))
            .unwrap_err()
            .contains("No Node.js version")
    );
}

#[test]
fn choose_never_passes_the_transform_types_flag() {
    for output in ["v22.7.0", "v22.18.0", "v23.0.0", "v26.0.0"] {
        assert!(
            !choose(&probe(Some(output)))
                .unwrap()
                .line
                .contains("--experimental-transform-types"),
            "{output}",
        );
    }
}

#[test]
fn choose_quotes_file_and_runner_paths_as_single_shell_arguments() {
    for path in [
        "src/with space.ts",
        "src/with'and\"quotes.ts",
        "src/with:semicolon.ts",
        "src/with&ampersand.ts",
        "src/with$(substitution).ts",
        "src/with`backticks`.ts",
    ] {
        let mut probe = probe(Some("v24.0.0"));
        probe.file = Path::new(path);
        assert_eq!(
            shlex::split(&choose(&probe).unwrap().line).unwrap(),
            ["node", path],
        );
        probe.node = None;
        probe.tsx = Some(Path::new("custom tools/$(bin)'tsx"));
        assert_eq!(
            shlex::split(&choose(&probe).unwrap().line).unwrap(),
            ["custom tools/$(bin)'tsx", path],
        );
    }
}

#[test]
fn choose_keeps_a_leading_hyphen_from_becoming_a_runner_flag() {
    let mut probe = probe(Some("v24.0.0"));
    probe.file = Path::new("--version.ts");
    assert_eq!(choose(&probe).unwrap().line, "node ./--version.ts");
}

#[test]
fn choose_refuses_newlines_in_paths() {
    let mut probe = probe(Some("v24.0.0"));
    probe.file = Path::new("src/with\nnewline.ts");
    assert!(choose(&probe).is_err());
    probe.node = None;
    probe.file = Path::new("src/main.ts");
    probe.tsx = Some(Path::new("tools/with\nnewline/tsx"));
    assert!(choose(&probe).is_err());
}

#[test]
fn choose_refuses_nul_bytes_in_paths() {
    let mut probe = probe(Some("v24.0.0"));
    probe.file = Path::new("src/with\0nul.ts");
    assert!(choose(&probe).is_err());
    probe.node = None;
    probe.file = Path::new("src/main.ts");
    probe.ts_node = Some(Path::new("tools/with\0nul/ts-node"));
    assert!(choose(&probe).is_err());
}

#[test]
fn choose_explains_the_stripping_limits_and_the_override() {
    let choice = choose(&probe(Some("v24.0.0"))).unwrap();
    for text in [
        "Node.js v24.0.0",
        "type stripping",
        "enums",
        "namespaces with runtime code",
        "parameter properties",
        "decorators",
        "file extensions",
        ".ts",
        "tsconfig paths",
    ] {
        assert!(choice.note.contains(text), "missing {text:?}");
    }
    assert!(
        choice
            .note
            .ends_with("Edit this run configuration to use another runner.")
    );
}

#[test]
fn is_runnable_accepts_typescript_source_extensions() {
    for path in ["main.ts", "main.mts", "main.cts"] {
        assert!(is_runnable(Path::new(path)), "{path}");
    }
}

#[test]
fn is_runnable_rejects_declarations_jsx_and_javascript() {
    for path in [
        "main.tsx",
        "main.d.ts",
        "main.d.mts",
        "main.d.cts",
        "main.js",
    ] {
        assert!(!is_runnable(Path::new(path)), "{path}");
    }
}

#[cfg(unix)]
mod node_probe {
    use std::{
        env, fs,
        os::unix::fs::{PermissionsExt, symlink},
        sync::atomic::AtomicBool,
    };

    use tempest_run::typescript::NodeVersions;

    use super::*;

    fn executable(path: &Path, script: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn resolves_node_and_runs_it_with_the_supplied_path() {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().join("package");
        executable(
            &cwd.join("tools/node"),
            r#"test "$1" = --version && test "$PATH" = tools && printf 'v24.0.0-rc.1\n'"#,
        );
        let mut cache = NodeVersions::default();
        let cancelled = AtomicBool::new(false);
        assert_eq!(cache.probe("missing".as_ref(), &cwd, &cancelled), None);
        assert_eq!(
            cache.probe("tools".as_ref(), &cwd, &cancelled),
            Some(version("v24.0.0")),
        );
    }

    #[test]
    fn a_node_shim_runs_in_each_package_and_caches_each_cwd_independently() {
        let temp = tempfile::tempdir().unwrap();
        let bin = temp.path().join("bin");
        let first = temp.path().join("first");
        let second = temp.path().join("second");
        for cwd in [&first, &second] {
            fs::create_dir(cwd).unwrap();
        }
        executable(
            &bin.join("dispatcher"),
            r#"test "${0##*/}" = node || exit 1
case "${PWD##*/}" in
    first) printf 'v22.18.0\n' ;;
    second) printf 'v24.0.0\n' ;;
    *) exit 1 ;;
esac
printf . >> calls"#,
        );
        symlink("dispatcher", bin.join("node")).unwrap();
        let path = env::join_paths([bin]).unwrap();
        let cancelled = AtomicBool::new(false);
        let mut cache = NodeVersions::default();
        for (cwd, expected) in [
            (&first, "v22.18.0"),
            (&second, "v24.0.0"),
            (&first, "v22.18.0"),
        ] {
            assert_eq!(cache.probe(&path, cwd, &cancelled), Some(version(expected)));
        }
        assert_eq!(fs::read(first.join("calls")).unwrap(), b".");
        assert_eq!(fs::read(second.join("calls")).unwrap(), b".");
    }

    #[test]
    fn replacing_node_invalidates_its_cached_version() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let node = root.join("node");
        let cancelled = AtomicBool::new(false);
        let mut cache = NodeVersions::default();
        executable(&node, "printf 'v22.6.0\\n'");
        assert_eq!(
            cache.probe(root.as_os_str(), root, &cancelled),
            Some(version("v22.6.0")),
        );
        executable(&node, "printf 'v26.13.1\\n'");
        assert_eq!(
            cache.probe(root.as_os_str(), root, &cancelled),
            Some(version("v26.13.1")),
        );
    }
}

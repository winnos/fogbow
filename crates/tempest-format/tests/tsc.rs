use std::{
    env, fs,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    time::Duration,
};

use tempest_format::{
    TscDiagnostic, TscError, TscLocation, check_typescript_project, parse_tsc_output,
};

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/ts-sample")
        .canonicalize()
        .unwrap()
}

fn captured() -> Vec<TscDiagnostic> {
    parse_tsc_output(&fixture(), include_str!("fixtures/tsc-output.txt"))
}

#[test]
fn parses_file_line_column_code_and_message() {
    let rows = captured();
    assert!(rows.contains(&TscDiagnostic {
        location: Some(TscLocation {
            path: fixture().join("src/session/store.ts"),
            line: 6,
            column: 7,
        }),
        code: "TS6133".into(),
        message: "'DEFAULT_RETRIES' is declared but its value is never read.".into(),
    }));
}

#[test]
fn continuation_lines_join_the_previous_message() {
    let rows = captured();
    let row = rows.iter().find(|row| row.code == "TS2322").unwrap();
    assert_eq!(
        row.message,
        "Type 'number | \"3\"' is not assignable to type 'number'.\n  Type 'string' is not assignable to type 'number'."
    );
}

#[test]
fn fileless_errors_go_to_the_project_group() {
    let rows = captured();
    let row = rows.iter().find(|row| row.code == "TS18003").unwrap();
    assert!(row.location.is_none());
    assert!(row.message.starts_with("No inputs were found"));
}

#[test]
fn paths_resolve_against_the_compiler_cwd() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let file = root.join("src (old)/bad.ts");
    fs::create_dir(file.parent().unwrap()).unwrap();
    fs::write(&file, "").unwrap();
    let output = format!(
        "src (old)/bad.ts(1,2): error TS1111: relative\n{}(3,4): error TS1112: absolute",
        file.display()
    );
    let rows = parse_tsc_output(&root, &output);
    assert_eq!(rows.len(), 2);
    for row in rows {
        assert_eq!(row.location.unwrap().path, file);
    }
}

#[test]
fn the_pinned_compiler_reports_the_known_error_in_a_ts() {
    let root = fixture();
    assert!(
        root.join("node_modules/typescript/bin/tsc").is_file(),
        "run fixtures/ts-sample/prepare.sh to install the pinned compiler"
    );
    let rows = check_typescript_project(
        &root,
        Path::new("tsconfig.json"),
        None,
        true,
        &env::var_os("PATH").unwrap(),
        Duration::from_secs(60),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert!(rows.iter().any(|row| {
        row.code == "TS2322"
            && row
                .location
                .as_ref()
                .is_some_and(|location| location.path == root.join("src/session/store.ts"))
    }));
}

#[cfg(unix)]
fn isolated_compiler() -> tempfile::TempDir {
    let compiler = fixture().join("node_modules/typescript");
    assert!(
        compiler.join("bin/tsc").is_file(),
        "run fixtures/ts-sample/prepare.sh to install the pinned compiler"
    );
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join("node_modules")).unwrap();
    std::os::unix::fs::symlink(compiler, root.path().join("node_modules/typescript")).unwrap();
    root
}

#[cfg(unix)]
fn check_fixture(root: &Path) -> Vec<TscDiagnostic> {
    check_typescript_project(
        root,
        Path::new("tsconfig.json"),
        None,
        true,
        &env::var_os("PATH").unwrap(),
        Duration::from_secs(60),
        &AtomicBool::new(false),
    )
    .unwrap()
}

#[cfg(unix)]
#[test]
fn a_solution_config_reports_errors_in_its_referenced_project() {
    let root = isolated_compiler();
    let root = root.path().canonicalize().unwrap();
    let package = root.join("package");
    fs::create_dir(&package).unwrap();
    fs::write(
        root.join("tsconfig.json"),
        r#"{"files":[],"references":[{"path":"./package"}]}"#,
    )
    .unwrap();
    fs::write(
        package.join("tsconfig.json"),
        r#"{"compilerOptions":{"composite":true},"files":["unopened.ts"]}"#,
    )
    .unwrap();
    let file = package.join("unopened.ts");
    fs::write(&file, "export const value: number = 'bad';\n").unwrap();
    let rows = check_fixture(&root);
    assert!(
        rows.iter().any(|row| {
            row.code == "TS2322"
                && row
                    .location
                    .as_ref()
                    .is_some_and(|location| location.path == file)
        }),
        "missing TS2322 from the referenced project: {rows:?}"
    );

    let entry = root.join("index.ts");
    fs::write(
        &entry,
        "import { value } from './package/unopened';\nexport const label: string = value;\n",
    )
    .unwrap();
    fs::write(&file, "export const value: number = 42;\n").unwrap();
    fs::write(
        root.join("tsconfig.json"),
        r#"{"files":["index.ts"],"references":[{"path":"./package"}]}"#,
    )
    .unwrap();
    let rows = check_fixture(&root);
    assert_eq!(
        rows.iter()
            .map(|row| (&*row.code, row.location.as_ref().unwrap().path.as_path()))
            .collect::<Vec<_>>(),
        [("TS2322", entry.as_path())]
    );
    assert!(!package.join("unopened.d.ts").exists());
    assert!(!package.join("tsconfig.tsbuildinfo").exists());
}

#[cfg(unix)]
#[test]
fn project_checks_leave_incremental_build_metadata_untouched() {
    let root = isolated_compiler();
    let root = root.path();
    fs::write(root.join("index.ts"), "export const value = 1;\n").unwrap();
    let config = root.join("tsconfig.json");
    fs::write(
        &config,
        r#"{"compilerOptions":{"incremental":true,"tsBuildInfoFile":"./existing.tsbuildinfo"},"files":["index.ts"]}"#,
    )
    .unwrap();
    let metadata = root.join("existing.tsbuildinfo");
    fs::write(&metadata, "existing build metadata").unwrap();
    assert!(check_fixture(root).is_empty());
    let bytes = fs::read(&metadata).unwrap();
    assert_eq!(
        bytes, b"existing build metadata",
        "compiler overwrote build metadata"
    );
    fs::write(
        &config,
        r#"{"compilerOptions":{"composite":true},"files":["index.ts"]}"#,
    )
    .unwrap();
    assert!(check_fixture(root).is_empty());
    assert!(!root.join("tsconfig.tsbuildinfo").exists());
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::{os::unix::fs::PermissionsExt, sync::atomic::Ordering, thread, time::Instant};

    fn stub(root: &Path, source: &str) {
        fs::create_dir_all(root.join("node_modules/typescript/bin")).unwrap();
        fs::write(root.join("node_modules/typescript/bin/tsc"), "").unwrap();
        fs::write(root.join("tsconfig.json"), "{}").unwrap();
        let node = root.join("node");
        fs::write(&node, format!("#!/bin/sh\n{source}\n")).unwrap();
        fs::set_permissions(node, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn an_untrusted_root_never_spawns_the_compiler() {
        let dir = tempfile::tempdir().unwrap();
        stub(dir.path(), ": > spawned");
        let result = check_typescript_project(
            dir.path(),
            Path::new("tsconfig.json"),
            None,
            false,
            dir.path().as_os_str(),
            Duration::from_secs(5),
            &AtomicBool::new(false),
        );
        assert!(!dir.path().join("spawned").exists());
        assert_eq!(result, Err(TscError::Untrusted));
    }

    #[test]
    fn a_configured_sdk_uses_its_sibling_bin() {
        let dir = tempfile::tempdir().unwrap();
        stub(dir.path(), r#"printf '%s\n' "$@" > args"#);
        fs::create_dir_all(dir.path().join("sdk/lib")).unwrap();
        fs::create_dir_all(dir.path().join("sdk/bin")).unwrap();
        fs::write(dir.path().join("sdk/bin/tsc"), "").unwrap();
        check_typescript_project(
            dir.path(),
            Path::new("tsconfig.json"),
            Some(Path::new("sdk/lib")),
            true,
            dir.path().as_os_str(),
            Duration::from_secs(5),
            &AtomicBool::new(false),
        )
        .unwrap();
        let args = fs::read_to_string(dir.path().join("args")).unwrap();
        let compiler = dir.path().canonicalize().unwrap().join("sdk/bin/tsc");
        let (_, compiler_args) = args.split_once("\n--\n").unwrap();
        assert_eq!(
            compiler_args,
            format!("{}\ntsconfig.json\n", compiler.display()),
        );
    }

    #[test]
    fn cancelling_a_running_check_kills_its_process_group() {
        let dir = tempfile::tempdir().unwrap();
        stub(
            dir.path(),
            r#"/bin/sleep 30 &
printf '%s\n' "$$ $!" > pids
wait"#,
        );
        let cancelled = AtomicBool::new(false);
        thread::scope(|scope| {
            let finished = scope.spawn(|| {
                check_typescript_project(
                    dir.path(),
                    Path::new("tsconfig.json"),
                    None,
                    true,
                    dir.path().as_os_str(),
                    Duration::from_secs(10),
                    &cancelled,
                )
            });
            let deadline = Instant::now() + Duration::from_secs(5);
            let pids = loop {
                if let Ok(record) = fs::read_to_string(dir.path().join("pids")) {
                    let pids = record
                        .split_whitespace()
                        .filter_map(|pid| pid.parse::<libc::pid_t>().ok())
                        .collect::<Vec<_>>();
                    if pids.len() == 2 {
                        break pids;
                    }
                }
                assert!(Instant::now() < deadline, "stub compiler never started");
                thread::sleep(Duration::from_millis(10));
            };
            cancelled.store(true, Ordering::Relaxed);
            assert_eq!(finished.join().unwrap(), Err(TscError::Cancelled));
            while unsafe { libc::killpg(pids[0], 0) } == 0 {
                assert!(
                    Instant::now() < deadline,
                    "compiler group survived cancellation: {pids:?}"
                );
                thread::sleep(Duration::from_millis(10));
            }
        });
    }
}

#[cfg(unix)]
mod failure_and_scale {
    use super::*;
    use std::{fmt::Write as _, os::unix::fs::PermissionsExt};

    fn node(root: &Path, source: &str) {
        let node = root.join("node");
        fs::write(&node, format!("#!/bin/sh\n{source}\n")).unwrap();
        fs::set_permissions(node, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn compiler(root: &Path) {
        fs::create_dir_all(root.join("node_modules/typescript/bin")).unwrap();
        fs::write(root.join("node_modules/typescript/bin/tsc"), "").unwrap();
    }

    fn check(root: &Path, path_env: &Path) -> Result<Vec<TscDiagnostic>, TscError> {
        check_typescript_project(
            root,
            Path::new("tsconfig.json"),
            None,
            true,
            path_env.as_os_str(),
            Duration::from_secs(10),
            &AtomicBool::new(false),
        )
    }

    #[test]
    fn an_empty_project_without_tsconfig_reports_it_and_spawns_nothing() {
        let dir = tempfile::tempdir().unwrap();
        compiler(dir.path());
        node(dir.path(), ": > spawned");
        assert_eq!(check(dir.path(), dir.path()), Err(TscError::MissingConfig));
        assert!(!dir.path().join("spawned").exists());
    }

    #[test]
    fn a_tsconfig_without_a_local_compiler_reports_missing_compiler() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("tsconfig.json"), "{}").unwrap();
        node(dir.path(), ": > spawned");
        assert_eq!(
            check(dir.path(), dir.path()),
            Err(TscError::MissingCompiler)
        );
        assert!(!dir.path().join("spawned").exists());
    }

    #[test]
    fn no_node_on_path_reports_missing_node() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("tsconfig.json"), "{}").unwrap();
        compiler(dir.path());
        let empty = tempfile::tempdir().unwrap();
        assert_eq!(check(dir.path(), empty.path()), Err(TscError::MissingNode));
    }

    #[test]
    fn a_compiler_that_crashes_without_diagnostics_fails_with_its_stderr() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("tsconfig.json"), "{}").unwrap();
        compiler(dir.path());
        node(dir.path(), "echo 'RangeError: heap exhausted' >&2\nexit 1");
        let Err(TscError::Failed(reason)) = check(dir.path(), dir.path()) else {
            panic!("a crash must not read as a clean project");
        };
        assert!(reason.contains("code 1"), "{reason}");
        assert!(reason.contains("heap exhausted"), "{reason}");
    }

    #[test]
    fn ten_thousand_errors_all_arrive_in_compiler_order() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("tsconfig.json"), "{}").unwrap();
        compiler(dir.path());
        fs::create_dir(dir.path().join("src")).unwrap();
        for file in ["a.ts", "b.ts"] {
            fs::write(dir.path().join("src").join(file), "").unwrap();
        }
        let mut output = String::new();
        for line in 1..=10_000 {
            let file = if line % 2 == 0 { "a.ts" } else { "b.ts" };
            writeln!(
                output,
                "src/{file}({line},1): error TS2322: Problem number {line}."
            )
            .unwrap();
        }
        fs::write(dir.path().join("out.txt"), output).unwrap();
        node(dir.path(), "/bin/cat out.txt\nexit 2");
        let rows = check(dir.path(), dir.path()).unwrap();
        assert_eq!(rows.len(), 10_000);
        let lines = rows
            .iter()
            .map(|row| row.location.as_ref().unwrap().line)
            .collect::<Vec<_>>();
        assert_eq!(lines, (1..=10_000).collect::<Vec<_>>());
        assert_eq!(rows[9_999].message, "Problem number 10000.");
    }

    #[test]
    fn a_symlinked_root_gives_canonical_paths_and_project_relative_messages() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        fs::create_dir_all(project.join("src")).unwrap();
        fs::write(project.join("tsconfig.json"), "{}").unwrap();
        fs::write(project.join("src/a.ts"), "").unwrap();
        compiler(&project);
        node(
            &project,
            r#"root=$(/bin/pwd -P)
printf "src/a.ts(2,3): error TS2307: Cannot find module '%s/src/b'.\n" "$root"
printf "  Imported from '%s/src/a.ts'.\n" "$root"
exit 2"#,
        );
        let alias = dir.path().join("alias");
        std::os::unix::fs::symlink(&project, &alias).unwrap();
        let rows = check(&alias, &alias).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].location.as_ref().unwrap().path,
            project.canonicalize().unwrap().join("src/a.ts")
        );
        assert_eq!(
            rows[0].message,
            "Cannot find module 'src/b'.\n  Imported from 'src/a.ts'."
        );
    }
}

#[test]
fn a_row_for_a_file_deleted_during_the_check_drops_with_its_continuation() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    fs::write(root.join("kept.ts"), "").unwrap();
    let output = "kept.ts(1,1): error TS1000: first.\n\
gone.ts(2,2): error TS2000: removed.\n  gone detail.\n\
kept.ts(3,3): error TS3000: last.\n";
    let rows = parse_tsc_output(&root, output);
    assert_eq!(
        rows.iter()
            .map(|row| (row.code.as_str(), row.message.as_str()))
            .collect::<Vec<_>>(),
        [("TS1000", "first."), ("TS3000", "last.")]
    );
}

#[cfg(unix)]
mod chosen_config {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn check(root: &Path, config: &str) -> Result<Vec<TscDiagnostic>, TscError> {
        check_typescript_project(
            root,
            Path::new(config),
            None,
            true,
            root.as_os_str(),
            Duration::from_secs(5),
            &AtomicBool::new(false),
        )
    }

    fn project() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join("node_modules/typescript/bin")).unwrap();
        fs::write(root.path().join("node_modules/typescript/bin/tsc"), "").unwrap();
        fs::create_dir_all(root.path().join("packages/api")).unwrap();
        fs::write(root.path().join("packages/api/issue.ts"), "").unwrap();
        fs::write(root.path().join("tsconfig.json"), "{}").unwrap();
        let node = root.path().join("node");
        fs::write(
            &node,
            r#"#!/bin/sh
printf '%s\n' "$5" > config.used
printf '%s\n' "$4" > compiler.used
printf 'packages/api/issue.ts(1,2): error TS2322: invalid type\n'
exit 2
"#,
        )
        .unwrap();
        fs::set_permissions(node, fs::Permissions::from_mode(0o755)).unwrap();
        root
    }

    #[test]
    fn a_nested_config_uses_its_nearest_compiler_and_resolves_rows_from_the_root() {
        let dir = project();
        let root = dir.path().canonicalize().unwrap();
        let config = "packages/api/tsconfig.json";
        fs::write(root.join(config), "{}").unwrap();
        let compiler = root.join("packages/api/node_modules/typescript/bin/tsc");
        fs::create_dir_all(compiler.parent().unwrap()).unwrap();
        fs::write(&compiler, "").unwrap();
        let rows = check(&root, config).unwrap();
        assert_eq!(
            rows[0].location.as_ref().unwrap().path,
            root.join("packages/api/issue.ts")
        );
        assert_eq!(
            fs::read_to_string(root.join("config.used")).unwrap().trim(),
            config
        );
        assert_eq!(
            fs::read_to_string(root.join("compiler.used"))
                .unwrap()
                .trim(),
            compiler.to_str().unwrap()
        );
    }

    #[test]
    fn a_missing_chosen_config_never_falls_back_to_the_root_config() {
        let dir = project();
        assert_eq!(
            check(dir.path(), "packages/api/tsconfig.json"),
            Err(TscError::MissingConfig)
        );
        assert!(!dir.path().join("config.used").exists());
    }

    #[test]
    fn the_root_config_still_reports_diagnostics() {
        let dir = project();
        assert_eq!(
            check(dir.path(), "tsconfig.json").unwrap()[0].code,
            "TS2322"
        );
        assert_eq!(
            fs::read_to_string(dir.path().join("config.used"))
                .unwrap()
                .trim(),
            "tsconfig.json"
        );
    }
}

#[cfg(unix)]
mod alias_overlay {
    use super::*;
    use std::collections::BTreeMap;
    use tempest_format::check_typescript_project_with_paths;

    fn project(paths: &str) -> tempfile::TempDir {
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        let compiler = root.join("node_modules/typescript");
        fs::create_dir_all(compiler.join("bin")).unwrap();
        fs::create_dir_all(compiler.join("lib")).unwrap();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("legacy")).unwrap();
        fs::write(root.join("src/Button.ts"), "export const Button = 1;").unwrap();
        fs::write(root.join("legacy/Button.ts"), "export const Button = 2;").unwrap();
        fs::write(root.join("main.ts"), "import { Button } from '@/Button';").unwrap();
        fs::write(
            root.join("tsconfig.json"),
            format!(r#"{{"compilerOptions":{paths}}}"#),
        )
        .unwrap();
        fs::write(compiler.join("bin/tsc"), "").unwrap();
        fs::write(
            compiler.join("lib/typescript.js"),
            r#"
const fs = require('node:fs');
const path = require('node:path');
module.exports = {
  sys: { realpath: fs.realpathSync, write: text => process.stdout.write(text),
         getCurrentDirectory: process.cwd },
  getParsedCommandLineOfConfigFile(file) {
    const config = JSON.parse(fs.readFileSync(file, 'utf8'));
    return { fileNames: ['main.ts'], options: config.compilerOptions, errors: [] };
  },
  createCompilerHost() { return {}; },
  createProgram({ options }) { return options; },
  getPreEmitDiagnostics(options) {
    const source = fs.readFileSync('main.ts', 'utf8');
    const specifier = source.split("'")[1];
    const capture = specifier.slice(2);
    const target = options.paths?.['@/*']?.[0]?.replace('*', capture);
    fs.writeFileSync('received', JSON.stringify({ argc: process.argv.length, target }));
    if (target && fs.existsSync(path.resolve(target + '.ts'))) return [];
    return ["main.ts(1,25): error TS2307: Cannot find module " + specifier + "\n"];
  },
  sortAndDeduplicateDiagnostics(rows) { return rows; },
  formatDiagnostics(rows) { return rows.join(''); },
};
"#,
        )
        .unwrap();
        project
    }

    fn check(project: &Path, paths: bool) -> Vec<TscDiagnostic> {
        let overlay = if paths {
            BTreeMap::from([("@/*".into(), vec![project.join("src/*")])])
        } else {
            BTreeMap::new()
        };
        check_typescript_project_with_paths(
            project,
            Path::new("tsconfig.json"),
            None,
            true,
            &env::var_os("PATH").unwrap(),
            Duration::from_secs(15),
            &AtomicBool::new(false),
            &overlay,
        )
        .unwrap()
    }

    #[test]
    fn the_overlay_resolves_an_alias_import_that_tsconfig_does_not_know() {
        let project = project("{}");
        assert_eq!(check(project.path(), false)[0].code, "TS2307");
        assert!(check(project.path(), true).is_empty());
    }

    #[test]
    fn tsconfig_paths_win_over_the_overlay() {
        let project = project(r#"{"paths":{"@/*":["legacy/*"]}}"#);
        assert!(check(project.path(), true).is_empty());
        let received: serde_json::Value =
            serde_json::from_slice(&fs::read(project.path().join("received")).unwrap()).unwrap();
        assert_eq!(received["target"], "legacy/Button");
    }

    #[test]
    fn no_overlay_argument_changes_nothing() {
        let project = project(r#"{"paths":{"@/*":["legacy/*"]}}"#);
        assert!(check(project.path(), false).is_empty());
        let received: serde_json::Value =
            serde_json::from_slice(&fs::read(project.path().join("received")).unwrap()).unwrap();
        assert_eq!(received["argc"], 3);
        assert_eq!(received["target"], "legacy/Button");
    }

    #[test]
    fn the_pinned_compiler_accepts_absolute_paths_with_a_base_url() {
        let project = isolated_compiler();
        let root = project.path().canonicalize().unwrap();
        fs::create_dir(root.join("src")).unwrap();
        fs::create_dir(root.join("legacy")).unwrap();
        fs::write(
            root.join("tsconfig.json"),
            r#"{"compilerOptions":{"baseUrl":"./legacy","module":"ESNext","moduleResolution":"Bundler"},
            "files":["main.ts"]}"#,
        ).unwrap();
        fs::write(
            root.join("main.ts"),
            "import { value } from '@/value';\nexport { value };",
        )
        .unwrap();
        fs::write(root.join("src/value.ts"), "export const value = 1;").unwrap();
        assert!(check_fixture(&root).iter().any(|row| row.code == "TS2307"));
        let overlay = BTreeMap::from([("@/*".into(), vec![root.join("src/*")])]);
        let rows = check_typescript_project_with_paths(
            &root,
            Path::new("tsconfig.json"),
            None,
            true,
            &env::var_os("PATH").unwrap(),
            Duration::from_secs(60),
            &AtomicBool::new(false),
            &overlay,
        )
        .unwrap();
        assert!(rows.is_empty(), "{rows:?}");
    }

    #[test]
    fn the_consumer_checks_types_from_a_references_own_aliases() {
        let fixture = isolated_compiler();
        let root = fixture.path().canonicalize().unwrap();
        let a = root.join("a");
        let b = root.join("b");
        fs::create_dir(&a).unwrap();
        fs::create_dir(&b).unwrap();
        fs::write(
            a.join("tsconfig.json"),
            r#"{"compilerOptions":{"composite":true},"include":["*.ts"]}"#,
        )
        .unwrap();
        fs::write(a.join("index.ts"), "export { value } from '@alias';").unwrap();
        fs::write(a.join("value.ts"), "export const value: number = 1;").unwrap();
        fs::write(
            b.join("tsconfig.json"),
            r#"{"references":[{"path":"../a"}],"include":["*.ts"]}"#,
        )
        .unwrap();
        fs::write(b.join("value.ts"), "export const value: string = 'local';").unwrap();
        fs::write(
            b.join("index.ts"),
            "import { value as local } from '@alias';\n\
             import { value } from '../a';\n\
             const valid: string = local;\n\
             const invalid: string = value;\n",
        )
        .unwrap();
        let overlays = [a, b.clone()].map(|project| {
            (
                project.join("tsconfig.json"),
                BTreeMap::from([("@alias".into(), vec![project.join("value.ts")])]),
            )
        });
        let rows = check_typescript_project_with_paths(
            &root,
            Path::new("b/tsconfig.json"),
            None,
            true,
            &env::var_os("PATH").unwrap(),
            Duration::from_secs(60),
            &AtomicBool::new(false),
            &BTreeMap::from(overlays),
        )
        .unwrap();
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].code, "TS2322");
        let location = rows[0].location.as_ref().unwrap();
        assert_eq!(location.path, b.join("index.ts"));
        assert_eq!(location.line, 4);
        assert!(!root.join("a/index.d.ts").exists());
    }
}

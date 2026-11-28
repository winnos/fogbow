#![cfg(unix)]

use std::{
    env, fs, io,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use tempest_format::{
    EslintPosition, EslintWorker, EslintWorkerError, Severity, TextEdit, Unavailable,
};
use tempest_process::Spec;
use tempfile::TempDir;

mod support;

const TIMEOUT: Duration = Duration::from_secs(10);

fn wait_until(mut condition: impl FnMut() -> bool) {
    let start = Instant::now();
    while !condition() {
        assert!(start.elapsed() < TIMEOUT, "condition did not become true");
        thread::sleep(Duration::from_millis(10));
    }
}

fn assert_group_gone(pid: u32) {
    let start = Instant::now();
    while unsafe { libc::killpg(pid as _, 0) } != -1
        || io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
    {
        if start.elapsed() >= TIMEOUT {
            unsafe { libc::killpg(pid as _, libc::SIGKILL) };
            panic!("worker process group {pid} survived");
        }
        thread::sleep(Duration::from_millis(10));
    }
}

mod fake {
    use super::*;

    const REPLY: &str = r#"printf '{"id":%s,"report":{"ignored":false,"diagnostics":[]}}\n' "$id""#;

    fn project() -> (TempDir, std::ffi::OsString) {
        let (dir, bin) = support::stub_project();
        support::stub_tool(dir.path(), "eslint", "exit 0");
        fs::write(dir.path().join("eslint.config.mjs"), "").unwrap();
        let path =
            env::join_paths([bin, PathBuf::from("/usr/bin"), PathBuf::from("/bin")]).unwrap();
        (dir, path)
    }

    fn command(dir: &Path, path: std::ffi::OsString, script: &str) -> Spec {
        Spec {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
            cwd: dir.to_owned(),
            env: vec![("PATH".into(), path)],
            env_remove: vec![],
        }
    }

    #[test]
    fn a_step_deadline_gives_up_without_killing_the_worker() {
        let (dir, path) = project();
        let script = format!(
            r#"id=0
while IFS= read -r request; do
    id=$((id+1))
    if [ "$id" = 1 ]; then
        printf ready > ready
        /bin/sleep 1
    fi
    {REPLY}
done"#
        );
        let worker =
            EslintWorker::spawn_with_command(dir.path(), true, command(dir.path(), path, &script))
                .unwrap();
        let pid = worker.pid();
        let deadline = Duration::from_millis(500);
        let result = worker.fix(Path::new("a.js"), "missingSemi()", deadline);
        assert!(
            matches!(result, Err(EslintWorkerError::TimedOut)),
            "{result:?}"
        );
        assert!(dir.path().join("ready").is_file(), "request was never sent");
        assert_eq!(worker.pid(), pid);
        worker.lint(Path::new("a.js"), "", TIMEOUT).unwrap();
        assert_eq!(worker.pid(), pid);
    }

    #[test]
    fn a_stderr_flood_does_not_block_requests() {
        let (dir, path) = project();
        let script = format!(
            "IFS= read -r request\n/usr/bin/head -c 4194304 /dev/zero >&2\nid=1\n{REPLY}\n/bin/cat >/dev/null"
        );
        let worker =
            EslintWorker::spawn_with_command(dir.path(), true, command(dir.path(), path, &script))
                .unwrap();
        let report = worker.lint(Path::new("a.js"), "", TIMEOUT).unwrap();
        assert!(!report.ignored);
    }

    #[test]
    fn shutdown_closes_stdin_and_reaps_within_the_grace_period() {
        let (dir, path) = project();
        let script = "printf ready > ready; /bin/cat >/dev/null; printf eof > eof";
        let worker =
            EslintWorker::spawn_with_command(dir.path(), true, command(dir.path(), path, script))
                .unwrap();
        let pid = worker.pid().unwrap();
        wait_until(|| dir.path().join("ready").is_file());
        worker.shutdown();
        assert_eq!(fs::read_to_string(dir.path().join("eof")).unwrap(), "eof");
        assert_eq!(worker.pid(), None);
        assert_group_gone(pid);
    }

    #[test]
    fn dropping_the_worker_kills_its_process_group() {
        let (dir, path) = project();
        let script = "/bin/sleep 60 & printf '%s' \"$!\" > child.pid; wait";
        let worker =
            EslintWorker::spawn_with_command(dir.path(), true, command(dir.path(), path, script))
                .unwrap();
        let pid = worker.pid().unwrap();
        wait_until(|| {
            fs::read_to_string(dir.path().join("child.pid"))
                .is_ok_and(|pid| pid.parse::<u32>().is_ok())
        });
        drop(worker);
        assert_group_gone(pid);
    }

    #[test]
    fn a_crash_restarts_once_and_a_second_crash_stops_the_worker() {
        let (dir, path) = project();
        let script = "printf '%s\n' \"$$\" >> starts; IFS= read -r request; kill -KILL $$";
        let worker =
            EslintWorker::spawn_with_command(dir.path(), true, command(dir.path(), path, script))
                .unwrap();
        let first = worker.pid().unwrap();
        let result = worker.lint(Path::new("a.js"), "", TIMEOUT);
        assert!(
            matches!(result, Err(EslintWorkerError::Failed(_))),
            "{result:?}"
        );
        wait_until(|| worker.pid().is_some_and(|pid| pid != first));
        assert_group_gone(first);
        let second = worker.pid().unwrap();
        let result = worker.lint(Path::new("a.js"), "", TIMEOUT);
        assert!(
            matches!(result, Err(EslintWorkerError::Stopped(_))),
            "{result:?}"
        );
        wait_until(|| worker.stopped_reason().is_some());
        assert_group_gone(second);
        assert_eq!(
            fs::read_to_string(dir.path().join("starts"))
                .unwrap()
                .lines()
                .count(),
            2
        );
        assert_eq!(worker.pid(), None);
    }

    #[test]
    fn an_untrusted_root_does_not_spawn_the_command() {
        let (dir, path) = project();
        let result = EslintWorker::spawn_with_command(
            dir.path(),
            false,
            command(dir.path(), path, "printf spawned > spawned"),
        );
        assert!(matches!(
            result,
            Err(EslintWorkerError::Unavailable(Unavailable::Untrusted))
        ));
        assert!(!dir.path().join("spawned").exists());
    }
}

mod real {
    use super::*;
    use std::{
        io::Write,
        process::{Child, Command, Stdio},
    };

    fn fixtures() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures")
    }

    fn fixture(name: &str) -> PathBuf {
        let package = fixtures().join(name);
        assert!(
            package.join("node_modules/.bin/eslint").is_file(),
            "Run fixtures/ts-sample/prepare.sh first to install {name}"
        );
        package
    }

    fn copy_package(name: &str) -> TempDir {
        let reference = fixture(name);
        let dir = support::project();
        symlink(
            reference.join("node_modules").canonicalize().unwrap(),
            dir.path().join("node_modules"),
        )
        .unwrap();
        fs::copy(
            reference.join("package.json"),
            dir.path().join("package.json"),
        )
        .unwrap();
        dir
    }

    fn lint_error(report: &tempest_format::EslintReport, text: &str) {
        let [error] = report.diagnostics.as_slice() else {
            panic!("{report:?}")
        };
        assert_eq!(error.start, EslintPosition { line: 0, column: 0 });
        assert_eq!(error.end, error.start);
        assert_eq!(error.severity, Severity::Error);
        assert!(error.fatal);
        assert!(error.message.contains(text), "{error:?}");
    }

    fn edit_config(path: &Path, text: &str, keep_mtime: bool) {
        let mtime = fs::metadata(path).unwrap().modified().unwrap();
        fs::write(path, text).unwrap();
        let mtime = if keep_mtime {
            mtime
        } else {
            mtime + Duration::from_secs(1)
        };
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(mtime)
            .unwrap();
    }

    #[test]
    #[ignore = "requires fixtures/ts-sample/prepare.sh"]
    fn flat_config_lint_reports_rule_ids_from_the_project_eslint() {
        let root = fixture("eslint-flat");
        let worker = EslintWorker::spawn(&root, true, None).unwrap();
        let report = worker
            .lint(Path::new("flat.js"), "'😀'; const unused = 1;\n", TIMEOUT)
            .unwrap();
        let [warning] = report.diagnostics.as_slice() else {
            panic!("{report:?}")
        };
        assert_eq!(warning.rule.as_deref(), Some("no-unused-vars"));
        assert_eq!(warning.severity, Severity::Warning);
        assert_eq!(
            warning.start,
            EslintPosition {
                line: 0,
                column: 12
            }
        );
        assert_eq!(
            warning.end,
            EslintPosition {
                line: 0,
                column: 18
            }
        );
    }

    #[test]
    #[ignore = "requires fixtures/ts-sample/prepare.sh"]
    fn legacy_eslintrc_lint_reports_rule_ids_with_eslint_9() {
        let root = fixture("eslint-legacy");
        let worker = EslintWorker::spawn(&root, true, None).unwrap();
        let file = root.join("legacy.js");
        let report = worker
            .lint(&file, &fs::read_to_string(&file).unwrap(), TIMEOUT)
            .unwrap();
        assert!(
            report
                .diagnostics
                .iter()
                .any(|d| d.rule.as_deref() == Some("no-unused-vars"))
        );
    }

    #[test]
    #[ignore = "requires fixtures/ts-sample/prepare.sh"]
    fn eslint_10_with_only_a_legacy_config_reports_one_migration_error() {
        let dir = copy_package("eslint-flat");
        fs::write(dir.path().join(".eslintrc.json"), "{}").unwrap();
        let worker = EslintWorker::spawn(dir.path(), true, None).unwrap();
        let report = worker
            .lint(Path::new("a.js"), "const unused = 1;", TIMEOUT)
            .unwrap();
        lint_error(
            &report,
            "ESLint 10 does not support .eslintrc; migrate to eslint.config.*",
        );
    }

    #[test]
    #[ignore = "requires fixtures/ts-sample/prepare.sh"]
    fn fix_returns_one_trimmed_edit_and_the_remaining_diagnostics() {
        let root = fixture("eslint-flat");
        let worker = EslintWorker::spawn(&root, true, None).unwrap();
        let file = Path::new("flat.js");
        let text = "const unused = 1\n";
        let actions = worker.lint_actions(file, text, TIMEOUT).unwrap();
        let semicolon = actions
            .diagnostics
            .iter()
            .find(|diagnostic| diagnostic.rule.as_deref() == Some("semi"))
            .expect("the worker should return the fixable ESLint message");
        let fixed = worker.fix(file, text, TIMEOUT).unwrap();
        assert_eq!(fixed.formatted.text, "const unused = 1;\n");
        assert_eq!(
            fixed.formatted.edit,
            Some(TextEdit {
                range: 16..16,
                text: ";".into()
            })
        );
        assert_eq!(semicolon.fix, fixed.formatted.edit);
        let [warning] = fixed.remaining.diagnostics.as_slice() else {
            panic!("{fixed:?}")
        };
        assert_eq!(warning.rule.as_deref(), Some("no-unused-vars"));
        assert!(
            worker
                .lint(file, text, TIMEOUT)
                .unwrap()
                .diagnostics
                .iter()
                .any(|d| d.rule.as_deref() == Some("semi"))
        );
    }

    #[test]
    #[ignore = "requires fixtures/ts-sample/prepare.sh"]
    fn an_ignored_file_is_reported_as_ignored_with_no_diagnostics() {
        let root = fixture("eslint-flat");
        let worker = EslintWorker::spawn(&root, true, None).unwrap();
        let report = worker
            .lint(Path::new("ignored.js"), "const unused = 1", TIMEOUT)
            .unwrap();
        assert!(report.ignored);
        assert!(report.diagnostics.is_empty());
    }

    #[test]
    #[ignore = "requires fixtures/ts-sample/prepare.sh"]
    fn a_config_that_throws_becomes_one_error_at_line_one() {
        let dir = copy_package("eslint-flat");
        fs::write(
            dir.path().join("eslint.config.mjs"),
            r#"
import { fileURLToPath } from "node:url";
const url = new URL(import.meta.url);
url.search = "";
throw Error(`config broke at ${fileURLToPath(url)} (${url})`);
"#,
        )
        .unwrap();
        let link = support::project();
        let root = link.path().join("project");
        symlink(dir.path(), &root).unwrap();
        let worker = EslintWorker::spawn(&root, true, None).unwrap();
        let report = worker.lint(Path::new("a.js"), "", TIMEOUT).unwrap();
        lint_error(
            &report,
            "config broke at eslint.config.mjs (eslint.config.mjs)",
        );
    }

    #[test]
    #[ignore = "requires fixtures/ts-sample/prepare.sh"]
    fn one_process_serves_a_flat_and_a_legacy_package() {
        let flat = fixture("eslint-flat");
        let legacy = fixture("eslint-legacy");
        let worker = EslintWorker::spawn(&fixtures(), true, None).unwrap();
        let pid = worker.pid();
        for file in [
            flat.join("flat.js"),
            legacy.join("legacy.js"),
            flat.join("flat.js"),
        ] {
            let report = worker.lint(&file, "const unused = 1;", TIMEOUT).unwrap();
            assert!(
                report
                    .diagnostics
                    .iter()
                    .any(|d| d.rule.as_deref() == Some("no-unused-vars"))
            );
            assert_eq!(worker.pid(), pid);
        }
    }

    #[test]
    #[ignore = "requires fixtures/ts-sample/prepare.sh"]
    fn an_eslint_9_flat_config_lints_from_a_sub_package() {
        let dir = copy_package("eslint-legacy");
        let web = dir.path().join("packages/web");
        fs::create_dir_all(&web).unwrap();
        fs::write(web.join("package.json"), "{}").unwrap();
        fs::write(
            dir.path().join("eslint.config.mjs"),
            r#"
import { basename } from "node:path";
export default [{
    files: ["packages/web/**/*.js"],
    plugins: {fixture: {rules: {cwd: {create(context) {
        if (basename(context.cwd) !== "web") throw Error("wrong package cwd");
        return {};
    }}}}},
    rules: {"no-unused-vars":"warn", "fixture/cwd":"error"},
}];
"#,
        )
        .unwrap();
        let worker = EslintWorker::spawn(dir.path(), true, None).unwrap();
        let report = worker
            .lint(&web.join("a.js"), "const unused = 1;", TIMEOUT)
            .unwrap();
        assert!(
            report
                .diagnostics
                .iter()
                .any(|d| d.rule.as_deref() == Some("no-unused-vars")),
            "{report:?}"
        );
    }

    #[test]
    #[ignore = "requires fixtures/ts-sample/prepare.sh"]
    fn eslint_9_uses_the_file_directory_for_a_nested_flat_config() {
        let dir = copy_package("eslint-legacy");
        let src = dir.path().join("src");
        fs::create_dir(&src).unwrap();
        fs::write(
            src.join("eslint.config.mjs"),
            "export default [{files:['*.js'], rules:{'no-unused-vars':'warn'}}];",
        )
        .unwrap();
        let worker = EslintWorker::spawn(dir.path(), true, None).unwrap();
        let report = worker
            .lint(&src.join("a.js"), "const unused = 1;", TIMEOUT)
            .unwrap();
        assert!(
            report
                .diagnostics
                .iter()
                .any(|d| d.rule.as_deref() == Some("no-unused-vars"))
        );
    }

    #[test]
    #[ignore = "requires fixtures/ts-sample/prepare.sh"]
    fn a_config_that_prints_to_stdout_does_not_break_the_protocol() {
        let dir = copy_package("eslint-flat");
        fs::write(
            dir.path().join("eslint.config.mjs"),
            r#"
import { writeSync } from "node:fs";
console.log(JSON.stringify({id:1,report:{ignored:true,diagnostics:[]}}));
console.info("config info");
console.debug("config debug");
writeSync(1, "not protocol JSON");
await new Promise(resolve => setTimeout(resolve, 80));
export default [{rules:{"no-unused-vars":"warn"}}];
"#,
        )
        .unwrap();
        let worker = EslintWorker::spawn(dir.path(), true, None).unwrap();
        let report = worker
            .lint(Path::new("a.js"), "const unused = 1;", TIMEOUT)
            .unwrap();
        assert!(!report.ignored);
        assert!(
            report
                .diagnostics
                .iter()
                .any(|d| d.rule.as_deref() == Some("no-unused-vars"))
        );
    }

    #[test]
    #[ignore = "requires fixtures/ts-sample/prepare.sh"]
    fn changing_a_config_on_disk_reloads_it_in_the_same_worker() {
        let dir = copy_package("eslint-flat");
        let path = dir.path().join("eslint.config.mjs");
        fs::write(&path, "export default [{rules:{'no-unused-vars':1}}];").unwrap();
        let worker = EslintWorker::spawn(dir.path(), true, None).unwrap();
        let pid = worker.pid();
        let lint = || {
            worker
                .lint(Path::new("a.js"), "const unused = 1;", TIMEOUT)
                .unwrap()
        };
        assert_eq!(lint().diagnostics[0].severity, Severity::Warning);
        edit_config(
            &path,
            "export default [{rules:{'no-unused-vars':2}}];",
            false,
        );
        assert_eq!(lint().diagnostics[0].severity, Severity::Error);
        assert_eq!(worker.pid(), pid);
    }

    #[test]
    #[ignore = "requires fixtures/ts-sample/prepare.sh"]
    fn reporting_a_config_save_reloads_even_with_the_same_mtime() {
        let dir = copy_package("eslint-legacy");
        let path = dir.path().join("package.json");
        let manifest = r#"{"devDependencies":{"eslint":"9.39.5"},"eslintConfig":{"root":true,"parserOptions":{"ecmaVersion":2022},"rules":{"no-unused-vars":1}}}"#;
        fs::write(&path, manifest).unwrap();
        let worker = EslintWorker::spawn(dir.path(), true, None).unwrap();
        let lint = || {
            worker
                .lint(Path::new("a.js"), "const unused = 1;", TIMEOUT)
                .unwrap()
        };
        assert_eq!(lint().diagnostics[0].severity, Severity::Warning);
        edit_config(
            &path,
            &manifest.replace(r#""no-unused-vars":1"#, r#""no-unused-vars":2"#),
            true,
        );
        worker.invalidate_config();
        assert_eq!(lint().diagnostics[0].severity, Severity::Error);
    }

    #[test]
    #[ignore = "requires fixtures/ts-sample/prepare.sh"]
    fn stdin_eof_exits_node_even_with_a_project_timer() {
        struct Guard(Child);
        impl Drop for Guard {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }

        let dir = copy_package("eslint-flat");
        let config = dir.path().join("eslint.config.mjs");
        fs::write(
            &config,
            r#"
import { writeFileSync } from "node:fs";
setInterval(() => {}, 1000);
writeFileSync(new URL("./ready", import.meta.url), "ready");
export default [{rules:{"no-unused-vars":"warn"}}];
"#,
        )
        .unwrap();
        let mut node = Guard(
            Command::new("node")
                .args(["-e", include_str!("../src/eslint_worker.js")])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .spawn()
                .unwrap(),
        );
        writeln!(
            node.0.stdin.as_mut().unwrap(),
            "{}",
            serde_json::json!({
                "id": 1,
                "op": "lint",
                "root": dir.path(),
                "cwd": dir.path(),
                "file": dir.path().join("a.js"),
                "config": "flat",
                "configFile": config,
                "reset": true,
                "text": "const unused = 1;"
            })
        )
        .unwrap();
        wait_until(|| dir.path().join("ready").is_file());
        assert!(node.0.try_wait().unwrap().is_none());
        drop(node.0.stdin.take());
        wait_until(|| {
            node.0
                .try_wait()
                .unwrap()
                .is_some_and(|status| status.success())
        });
    }
}

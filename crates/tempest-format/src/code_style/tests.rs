use std::{
    env, fs, io,
    os::unix::fs::symlink,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

use serde_json::json;

use super::prettier_style;
use crate::{Document, Tool, ToolError, Unavailable};

const WAIT: Duration = Duration::from_secs(15);
const CONFIG: &str = r#"
const { writeFileSync } = require("node:fs");
const path = require("node:path");
writeFileSync("prettier-read", "");
console.log("a project configuration may log");
exports.resolveConfig = async (file, { editorconfig }) => {
  if (file !== path.join(process.cwd(), "src", "a.ts")) throw Error("wrong document");
  const config = { singleQuote: true, semi: false, trailingComma: "es5",
    bracketSpacing: false };
  return editorconfig ? { ...config, tabWidth: 6, useTabs: true } : config;
};
exports.resolveConfigFile = async file => path.join(path.dirname(file), ".prettierrc");
"#;

fn project(module: &str) -> tempfile::TempDir {
    let project = tempfile::Builder::new()
        .prefix("Prettier style ")
        .tempdir()
        .unwrap();
    let root = project.path();
    fs::create_dir_all(root.join("node_modules/.bin")).unwrap();
    fs::create_dir(root.join("node_modules/prettier")).unwrap();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"devDependencies":{"prettier":"3"}}"#,
    )
    .unwrap();
    fs::write(root.join("node_modules/prettier/index.js"), module).unwrap();
    symlink("/usr/bin/true", root.join("node_modules/.bin/prettier")).unwrap();
    project
}

fn document(root: &Path, trusted: bool) -> Document<'_> {
    Document {
        project_root: root,
        path: Path::new("src/a.ts"),
        text: "",
        trusted,
        path_env: None,
    }
}

#[test]
fn prettier_values_are_read_with_and_without_editorconfig() {
    let project = project(CONFIG);
    let path_env = env::var_os("PATH").unwrap();
    let mut document = document(project.path(), true);
    document.path_env = Some(&path_env);
    let style = prettier_style(&document, WAIT, &AtomicBool::new(false)).unwrap();
    assert_eq!(
        style.with_editorconfig,
        json!({
            "singleQuote": true, "semi": false, "trailingComma": "es5",
            "bracketSpacing": false, "tabWidth": 6, "useTabs": true
        })
    );
    assert_eq!(
        style.without_editorconfig,
        json!({
            "singleQuote": true, "semi": false, "trailingComma": "es5",
            "bracketSpacing": false
        })
    );
}

#[test]
fn the_config_file_path_is_reported() {
    let project = project(CONFIG);
    let root = project.path().canonicalize().unwrap();
    let style = prettier_style(
        &document(project.path(), true),
        WAIT,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(style.config_file, Some(root.join("src/.prettierrc")));
}

#[test]
fn an_untrusted_project_is_not_read() {
    let project = project(CONFIG);
    let result = prettier_style(
        &document(project.path(), false),
        WAIT,
        &AtomicBool::new(false),
    );
    assert!(
        !project.path().join("prettier-read").exists(),
        "the untrusted module ran"
    );
    assert!(
        matches!(result, Err(ToolError::Unavailable(Unavailable::Untrusted))),
        "{result:?}"
    );
}

#[test]
fn a_missing_prettier_or_failed_read_is_an_error() {
    let project = project(r#"exports.resolveConfig = () => { throw Error("invalid style"); };"#);
    let root = project.path();
    let document = document(root, true);
    let cancelled = AtomicBool::new(false);
    let result = prettier_style(&document, WAIT, &cancelled);
    assert!(
        matches!(result, Err(ToolError::Failed { code: Some(1), message }) if message.contains("invalid style"))
    );

    fs::remove_file(root.join("node_modules/.bin/prettier")).unwrap();
    let result = prettier_style(&document, WAIT, &cancelled);
    assert!(matches!(
        result,
        Err(ToolError::Unavailable(Unavailable::ToolMissing(
            Tool::Prettier
        )))
    ));
}

#[test]
fn a_cancelled_read_kills_its_process_group() {
    let project = project(
        r#"
const { spawn } = require("node:child_process");
const { writeFileSync } = require("node:fs");
exports.resolveConfig = async () => {
  const child = spawn("/bin/sleep", ["60"]);
  writeFileSync("style-pids", `${process.pid} ${child.pid}\n`);
  await new Promise(() => {});
};
"#,
    );
    let root = project.path();
    let cancelled = AtomicBool::new(false);
    let (pids, result) = thread::scope(|scope| {
        let read = scope.spawn(|| prettier_style(&document(root, true), WAIT * 2, &cancelled));
        let started = Instant::now();
        let pids = loop {
            if let Ok(text) = fs::read_to_string(root.join("style-pids"))
                && let Some((leader, child)) = text.trim().split_once(' ')
                && let (Ok(leader), Ok(child)) =
                    (leader.parse::<libc::pid_t>(), child.parse::<libc::pid_t>())
            {
                assert_eq!(unsafe { libc::getpgid(child) }, leader);
                break Some(leader);
            }
            if started.elapsed() >= WAIT {
                break None;
            }
            thread::sleep(Duration::from_millis(10));
        };
        cancelled.store(true, Ordering::Relaxed);
        (pids, read.join().unwrap())
    });
    let leader = pids.expect("Prettier did not start a child");
    assert!(matches!(result, Err(ToolError::Cancelled)), "{result:?}");
    let started = Instant::now();
    while unsafe { libc::killpg(leader, 0) } == 0
        || io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
    {
        assert!(started.elapsed() < WAIT, "Prettier process group survived");
        thread::sleep(Duration::from_millis(10));
    }
}

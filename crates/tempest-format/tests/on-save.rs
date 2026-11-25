#![cfg(unix)]

mod support;

use std::{
    ffi::OsStr,
    fs,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use support::{REAL_TOOL_TIMEOUT, real_tool_project, script_tool as stub_tool, stub_project};
use tempest_format::{
    Document, SaveOutcome, SaveRequest, Step, StepKind, StepOutcome, eslint_fix, prettier_format,
    run_on_save, start_on_save,
};

const STUB_TIMEOUT: Duration = Duration::from_secs(3);
const ESLINT_APPEND: &str =
    r#"body=$(/bin/cat); printf '[{"messages":[],"output":"%sE"}]' "$body""#;
const PRETTIER_APPEND: &str = r#"/bin/cat; printf P"#;
const BLOCKING_PRETTIER: &str =
    ": > started\nwhile [ ! -f release ]; do /bin/sleep 0.01; done\n/bin/cat\nprintf P";

fn request(
    root: &Path,
    path_env: Option<&OsStr>,
    file: &str,
    text: &str,
    kinds: &[StepKind],
    timeout: Duration,
) -> SaveRequest {
    SaveRequest {
        project_root: root.to_owned(),
        path: root.join(file),
        text: text.into(),
        trusted: true,
        path_env: path_env.map(OsStr::to_owned),
        steps: kinds.iter().map(|&kind| Step { kind, timeout }).collect(),
    }
}

fn run(request: SaveRequest) -> SaveOutcome {
    run_on_save(request, &AtomicBool::new(false))
}

fn applied(input: &str, outcome: &SaveOutcome) -> String {
    let mut text = input.to_owned();
    if let Some(edit) = &outcome.edit {
        text.replace_range(edit.range.clone(), &edit.text);
    }
    text
}

fn wait_until_started(root: &Path) {
    let start = Instant::now();
    while !root.join("started").exists() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "waiting for tool fixture"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn start_returns_before_a_slow_step_finishes() {
    let (root, node) = stub_project();
    stub_tool(root.path(), "prettier", BLOCKING_PRETTIER);
    let (send, recv) = mpsc::channel();
    let input = request(
        root.path(),
        Some(node.as_os_str()),
        "file.js",
        "seed",
        &[StepKind::Prettier],
        Duration::from_secs(12),
    );
    start_on_save(input, move |outcome| {
        send.send(outcome).unwrap();
    });
    assert!(matches!(recv.try_recv(), Err(mpsc::TryRecvError::Empty)));
    wait_until_started(root.path());
    assert!(matches!(recv.try_recv(), Err(mpsc::TryRecvError::Empty)));
    fs::write(root.path().join("release"), "").unwrap();
    let result = recv.recv_timeout(Duration::from_secs(3)).unwrap();
    assert_eq!(applied("seed", &result), "seedP");
}

#[test]
fn steps_run_in_the_given_order_and_chain_their_text() {
    let (root, node) = stub_project();
    stub_tool(root.path(), "eslint", ESLINT_APPEND);
    stub_tool(root.path(), "prettier", PRETTIER_APPEND);
    for (kinds, expected) in [
        ([StepKind::EslintFix, StepKind::Prettier], "seedEP"),
        ([StepKind::Prettier, StepKind::EslintFix], "seedPE"),
    ] {
        let result = run(request(
            root.path(),
            Some(node.as_os_str()),
            "file.js",
            "seed",
            &kinds,
            STUB_TIMEOUT,
        ));
        assert_eq!(applied("seed", &result), expected);
        assert_eq!(
            result
                .steps
                .iter()
                .map(|report| report.kind)
                .collect::<Vec<_>>(),
            kinds
        );
        assert!(
            result
                .steps
                .iter()
                .all(|report| report.outcome == StepOutcome::Changed)
        );
    }
}

#[test]
fn failed_step_is_reported_and_later_steps_still_run_on_the_last_good_text() {
    let (root, node) = stub_project();
    stub_tool(root.path(), "eslint", "printf 'bad config' >&2; exit 2");
    stub_tool(root.path(), "prettier", PRETTIER_APPEND);
    let result = run(request(
        root.path(),
        Some(node.as_os_str()),
        "file.js",
        "seed",
        &[StepKind::EslintFix, StepKind::Prettier],
        STUB_TIMEOUT,
    ));
    assert!(
        matches!(&result.steps[0].outcome, StepOutcome::Failed { reason } if reason.contains("bad config"))
    );
    assert_eq!(result.steps[1].outcome, StepOutcome::Changed);
    assert_eq!(applied("seed", &result), "seedP");
}

#[test]
fn timed_out_step_is_reported_and_does_not_delay_past_its_timeout() {
    let (root, node) = stub_project();
    stub_tool(root.path(), "eslint", "/bin/sleep 6");
    stub_tool(root.path(), "prettier", PRETTIER_APPEND);
    let mut input = request(
        root.path(),
        Some(node.as_os_str()),
        "file.js",
        "seed",
        &[StepKind::EslintFix, StepKind::Prettier],
        STUB_TIMEOUT,
    );
    let timeout = Duration::from_secs(1);
    input.steps[0].timeout = timeout;
    let start = Instant::now();
    let result = run(input);
    assert!(
        matches!(&result.steps[0].outcome, StepOutcome::Failed { reason } if reason.contains("timed out"))
    );
    assert!(start.elapsed() < timeout * 5);
    assert_eq!(result.steps[1].outcome, StepOutcome::Changed);
    assert_eq!(applied("seed", &result), "seedP");
}

#[test]
fn untrusted_folder_skips_every_step_and_returns_no_edit() {
    let (root, node) = stub_project();
    stub_tool(root.path(), "eslint", ": > ran; printf '[]'");
    stub_tool(root.path(), "prettier", ": > ran; /bin/cat");
    let mut input = request(
        root.path(),
        Some(node.as_os_str()),
        "file.js",
        "seed",
        &[StepKind::EslintFix, StepKind::Prettier],
        STUB_TIMEOUT,
    );
    input.trusted = false;
    let result = run(input);
    assert_eq!(result.steps.len(), 2);
    assert!(result.steps.iter().all(|step| matches!(&step.outcome, StepOutcome::Skipped { reason } if reason.contains("trusted"))));
    assert!(!root.path().join("ran").exists());
    assert!(result.edit.is_none());
}

#[test]
fn missing_tool_is_skipped_not_failed() {
    let (root, node) = stub_project();
    stub_tool(root.path(), "prettier", PRETTIER_APPEND);
    let result = run(request(
        root.path(),
        Some(node.as_os_str()),
        "file.js",
        "seed",
        &[StepKind::EslintFix, StepKind::Prettier],
        STUB_TIMEOUT,
    ));
    assert!(
        matches!(&result.steps[0].outcome, StepOutcome::Skipped { reason } if reason.contains("eslint"))
    );
    assert_eq!(result.steps[1].outcome, StepOutcome::Changed);
}

#[test]
fn undeclared_tool_is_skipped_even_when_installed() {
    let (root, node) = stub_project();
    fs::write(root.path().join("package.json"), "{}").unwrap();
    stub_tool(root.path(), "prettier", ": > ran; /bin/cat");
    let result = run(request(
        root.path(),
        Some(node.as_os_str()),
        "file.js",
        "seed",
        &[StepKind::Prettier],
        STUB_TIMEOUT,
    ));
    assert!(
        matches!(&result.steps[0].outcome, StepOutcome::Skipped { reason } if reason.contains("declares"))
    );
    assert!(!root.path().join("ran").exists());
    assert!(result.edit.is_none());
}

#[test]
fn no_steps_returns_no_edit() {
    let (root, node) = stub_project();
    stub_tool(root.path(), "prettier", PRETTIER_APPEND);
    let result = run(request(
        root.path(),
        Some(node.as_os_str()),
        "file.js",
        "seed",
        &[],
        STUB_TIMEOUT,
    ));
    assert!(result.steps.is_empty());
    assert!(result.edit.is_none());
    assert!(result.line_ending.is_none());
}

#[test]
fn callback_runs_exactly_once() {
    let (root, node) = stub_project();
    let (send, recv) = mpsc::channel();
    let input = request(
        root.path(),
        Some(node.as_os_str()),
        "file.js",
        "seed",
        &[],
        STUB_TIMEOUT,
    );
    let caller = thread::current().id();
    start_on_save(input, move |outcome| {
        send.send((thread::current().id(), outcome)).unwrap();
    });
    let (worker, result) = recv.recv_timeout(Duration::from_secs(3)).unwrap();
    assert_ne!(worker, caller);
    assert!(result.steps.is_empty());
    assert!(matches!(
        recv.recv_timeout(Duration::from_secs(3)),
        Err(mpsc::RecvTimeoutError::Disconnected)
    ));
}

#[test]
fn cancelling_a_running_save_discards_the_edit_and_skips_later_steps() {
    let (root, node) = stub_project();
    stub_tool(root.path(), "prettier", BLOCKING_PRETTIER);
    stub_tool(root.path(), "eslint", ": > eslint-ran; printf '[]'");
    let input = request(
        root.path(),
        Some(node.as_os_str()),
        "file.js",
        "seed",
        &[StepKind::Prettier, StepKind::EslintFix],
        Duration::from_secs(12),
    );
    let cancelled = AtomicBool::new(false);
    let result = thread::scope(|scope| {
        let job = scope.spawn(|| run_on_save(input, &cancelled));
        wait_until_started(root.path());
        cancelled.store(true, Ordering::Release);
        fs::write(root.path().join("release"), "").unwrap();
        job.join().unwrap()
    });
    assert_eq!(result.steps[0].outcome, StepOutcome::Changed);
    assert_eq!(
        result.steps[1].outcome,
        StepOutcome::Skipped {
            reason: "Save was cancelled".into()
        }
    );
    assert!(!root.path().join("eslint-ran").exists());
    assert!(result.edit.is_none());
}

#[test]
fn real_pipeline_fixes_then_formats() {
    let root = real_tool_project();
    fs::write(root.path().join(".prettierrc"), r#"{"semi":false}"#).unwrap();
    let path = root.path().join("fixable.js");
    let text = fs::read_to_string(&path).unwrap();
    let document = Document {
        project_root: root.path(),
        path: &path,
        text: &text,
        trusted: true,
        path_env: None,
    };
    let fixed = eslint_fix(&document, REAL_TOOL_TIMEOUT).unwrap();
    let direct = prettier_format(
        &Document {
            text: &fixed.formatted.text,
            ..document
        },
        REAL_TOOL_TIMEOUT,
    )
    .unwrap();
    let result = run(request(
        root.path(),
        None,
        "fixable.js",
        &text,
        &[StepKind::EslintFix, StepKind::Prettier],
        REAL_TOOL_TIMEOUT,
    ));
    assert_eq!(applied(&text, &result), direct.text);
    assert_eq!(direct.text, "const a = 1\nconst b = a\n");
    assert!(
        result
            .steps
            .iter()
            .all(|step| step.outcome == StepOutcome::Changed)
    );
    assert_eq!(fs::read_to_string(path).unwrap(), text);
}

#[test]
fn real_pipeline_survives_a_syntax_error() {
    let root = real_tool_project();
    let result = run(request(
        root.path(),
        None,
        "lint.js",
        "const x = ;\n",
        &[StepKind::EslintFix, StepKind::Prettier],
        REAL_TOOL_TIMEOUT,
    ));
    assert_eq!(result.steps.len(), 2);
    assert!(
        result
            .steps
            .iter()
            .all(|step| matches!(&step.outcome, StepOutcome::Failed { .. }))
    );
    assert!(result.edit.is_none());
}

#[test]
fn failing_last_step_keeps_the_earlier_steps_edit() {
    let (root, node) = stub_project();
    stub_tool(root.path(), "eslint", ESLINT_APPEND);
    stub_tool(root.path(), "prettier", "printf 'boom' >&2; exit 2");
    let result = run(request(
        root.path(),
        Some(node.as_os_str()),
        "file.js",
        "seed",
        &[StepKind::EslintFix, StepKind::Prettier],
        STUB_TIMEOUT,
    ));
    assert_eq!(result.steps[0].outcome, StepOutcome::Changed);
    assert!(
        matches!(&result.steps[1].outcome, StepOutcome::Failed { reason } if reason.contains("boom"))
    );
    assert_eq!(applied("seed", &result), "seedE");
}

#[test]
fn save_cancelled_before_it_starts_spawns_nothing() {
    let (root, node) = stub_project();
    stub_tool(root.path(), "eslint", ": > ran; printf '[]'");
    stub_tool(root.path(), "prettier", ": > ran; /bin/cat");
    let result = run_on_save(
        request(
            root.path(),
            Some(node.as_os_str()),
            "file.js",
            "seed",
            &[StepKind::EslintFix, StepKind::Prettier],
            STUB_TIMEOUT,
        ),
        &AtomicBool::new(true),
    );
    assert!(result.steps.iter().all(|step| matches!(
        &step.outcome,
        StepOutcome::Skipped { reason } if reason == "Save was cancelled"
    )));
    assert!(!root.path().join("ran").exists());
    assert!(result.edit.is_none());
}

#[test]
fn real_pipeline_formats_when_eslint_has_no_config() {
    let root = real_tool_project();
    fs::remove_file(root.path().join("eslint.config.mjs")).unwrap();
    let text = fs::read_to_string(root.path().join("unformatted.js")).unwrap();
    let result = run(request(
        root.path(),
        None,
        "unformatted.js",
        &text,
        &[StepKind::EslintFix, StepKind::Prettier],
        REAL_TOOL_TIMEOUT,
    ));
    assert!(matches!(
        &result.steps[0].outcome,
        StepOutcome::Failed { .. }
    ));
    assert_eq!(result.steps[1].outcome, StepOutcome::Changed);
    assert_eq!(
        applied(&text, &result),
        "const answer = { value: 42, items: [1, 2] };\n"
    );
}

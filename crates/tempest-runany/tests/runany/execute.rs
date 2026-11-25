use std::{fs, os::unix::fs::symlink, path::Path};

use sha2::Digest;
use tempest_process::{ExitStatus, ProcessError};
use tempest_run::{PackageManager, RunError};
use tempest_runany::{
    Catalog, EntryKind, ExecuteError, ExecuteRequest, History, HistoryEntry, Query,
    RunConfiguration, Source, Suggestion, Target, execute, execute_with_env, suggest,
};

use crate::support::{Fixture, until_exit};

const SCRIPT: &str = "pnpm run dev (site)";

fn command(fixture: &Fixture, cwd: &Path, body: &str) -> RunConfiguration {
    RunConfiguration {
        name: "Run task".into(),
        target: Target::Command {
            line: format!("{}; {body}", fixture.pids.mark()),
            cwd: cwd.to_owned(),
        },
    }
}

fn typed(fixture: &Fixture, body: &str) -> Suggestion {
    fixture.suggestion(&format!("{}; {body}", fixture.pids.mark()))
}

fn config_suggestion(fixture: &Fixture, config: RunConfiguration) -> Suggestion {
    let catalog = Catalog::discover(&fixture.project).unwrap();
    suggest(&Query {
        line: &config.name,
        catalog: &catalog,
        configurations: std::slice::from_ref(&config),
        history: &[],
        limit: 1,
    })
    .pop()
    .unwrap()
}

fn history_unwritten(fixture: &Fixture) {
    assert!(fixture.history.entries().is_empty());
    assert_eq!(
        fs::read_dir(fixture.app_support.join("run-anything/v1"))
            .unwrap()
            .count(),
        0
    );
}

#[test]
fn runs_a_script_suggestion_through_the_detected_manager() {
    let mut fixture = Fixture::new();
    fixture.approve();
    fixture.install_manager("exec /usr/bin/printf 'ran script'");
    let suggestion = fixture.suggestion(SCRIPT);
    assert_eq!(suggestion.source, Source::Script);
    let started = fixture.run(&suggestion).unwrap();
    let (stdout, stderr, status) = until_exit(&started.running);
    assert_eq!(status, ExitStatus::Code(0));
    assert_eq!(stdout, b"ran script");
    assert!(stderr.is_empty());
    assert_eq!(
        fs::read(fixture.member.join("manager.argv")).unwrap(),
        b"run\ndev\n"
    );
    let cwd = fs::read_to_string(fixture.member.join("manager.cwd")).unwrap();
    assert_eq!(Path::new(cwd.trim_end()), fixture.member);
    assert_eq!(
        fs::read(fixture.member.join("manager.path")).unwrap(),
        fixture.bin.as_os_str().as_encoded_bytes()
    );
    fixture.pids.assert_gone(1);
}

#[test]
fn runs_a_command_line_with_shell_operators() {
    let mut fixture = Fixture::new();
    fixture.approve();
    let suggestion = typed(&fixture, "printf one && printf two");
    assert_eq!(suggestion.source, Source::Typed);
    let started = fixture.run(&suggestion).unwrap();
    let (stdout, _, status) = until_exit(&started.running);
    assert_eq!(status, ExitStatus::Code(0));
    assert_eq!(stdout, b"onetwo");
    fixture.pids.assert_gone(1);
}

#[test]
fn runs_a_command_in_the_project_root_with_the_supplied_path() {
    let mut fixture = Fixture::new();
    fixture.approve();
    let suggestion = typed(&fixture, "pwd -P; printf '%s' \"$PATH\"");
    let started = fixture.run(&suggestion).unwrap();
    let (stdout, _, status) = until_exit(&started.running);
    assert_eq!(status, ExitStatus::Code(0));
    let (cwd, path) = std::str::from_utf8(&stdout)
        .unwrap()
        .split_once('\n')
        .unwrap();
    assert_eq!(Path::new(cwd), fixture.project);
    assert_eq!(Path::new(path), fixture.bin);
    fixture.pids.assert_gone(1);
}

#[test]
fn runs_a_command_configuration_in_its_directory() {
    let mut fixture = Fixture::new();
    fixture.approve();
    let config = command(&fixture, &fixture.member, "pwd -P");
    let suggestion = config_suggestion(&fixture, config);
    let started = fixture.run(&suggestion).unwrap();
    let (stdout, _, status) = until_exit(&started.running);
    assert_eq!(status, ExitStatus::Code(0));
    assert_eq!(
        Path::new(std::str::from_utf8(&stdout).unwrap().trim_end()),
        fixture.member
    );
    assert_eq!(fixture.history.entries()[0].line, "Run task");
    assert_eq!(fixture.history.entries()[0].kind, EntryKind::Config);
    fixture.pids.assert_gone(1);
}

#[test]
fn refuses_an_untrusted_project_on_both_routes() {
    let mut fixture = Fixture::new();
    fixture.install_manager("exec /usr/bin/true");
    let script = fixture.suggestion(SCRIPT);
    let shell = typed(&fixture, "printf unexpected");
    for suggestion in [&script, &shell] {
        assert!(matches!(
            fixture.run(suggestion),
            Err(ExecuteError::Untrusted)
        ));
    }
    fixture.approve();
    fs::write(fixture.app_support.join("trust.json"), "[]").unwrap();
    assert!(fixture.trust.is_trusted(&fixture.project));
    for suggestion in [&script, &shell] {
        assert!(matches!(
            fixture.run(suggestion),
            Err(ExecuteError::Untrusted)
        ));
    }
    history_unwritten(&fixture);
    fixture.pids.assert_gone(0);
}

#[test]
fn refuses_a_directory_outside_the_project() {
    let mut fixture = Fixture::new();
    fixture.approve();
    fixture.install_manager("exec /usr/bin/true");
    let outside = fixture.project.with_file_name("outside");
    fs::create_dir(&outside).unwrap();
    fs::copy(
        fixture.member.join("package.json"),
        outside.join("package.json"),
    )
    .unwrap();
    let symlink_path = fixture.project.join("escape");
    symlink(&outside, &symlink_path).unwrap();
    for cwd in [fixture.project.join("../outside"), symlink_path] {
        let config = command(&fixture, &cwd, "printf unexpected");
        let suggestion = config_suggestion(&fixture, config);
        assert!(matches!(
            fixture.run(&suggestion),
            Err(ExecuteError::OutsideProject)
        ));
        let mut suggestion = fixture.suggestion(SCRIPT);
        suggestion.target = Target::Script {
            package_dir: cwd,
            script: "dev".into(),
        };
        assert!(matches!(
            fixture.run(&suggestion),
            Err(ExecuteError::Script(RunError::UnknownScript))
        ));
    }
    history_unwritten(&fixture);
    fixture.pids.assert_gone(0);
}

#[test]
fn records_history_after_a_successful_spawn() {
    let mut fixture = Fixture::new();
    fixture.approve();
    fixture.install_manager("exec /bin/sleep 60");
    let suggestion = fixture.suggestion(SCRIPT);
    let started = fixture.run(&suggestion).unwrap();
    fixture.pids.wait_for_pids(1);
    started.history.unwrap();
    let entries = fixture.history.entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].line, SCRIPT);
    assert_eq!(entries[0].kind, EntryKind::Script);
    assert_eq!(entries[0].count, 1);
    assert!(entries[0].last_run_ms > 0);
    assert!(started.running.killer().kill());
    assert!(matches!(
        until_exit(&started.running).2,
        ExitStatus::Signal(_)
    ));
    fixture.pids.assert_gone(1);
}

#[test]
fn history_keeps_same_named_workspace_scripts_separate() {
    let mut fixture = Fixture::new();
    fixture.approve();
    fixture.install_manager("exec /usr/bin/true");
    let second = fixture.project.join("second");
    fs::create_dir(&second).unwrap();
    fs::copy(
        fixture.member.join("package.json"),
        second.join("package.json"),
    )
    .unwrap();
    fs::write(
        fixture.project.join("package.json"),
        r#"{"workspaces":["member","second"]}"#,
    )
    .unwrap();
    let catalog = Catalog::discover(&fixture.project).unwrap();
    let suggestions = |history: &[HistoryEntry]| {
        suggest(&Query {
            line: SCRIPT,
            catalog: &catalog,
            configurations: &[],
            history,
            limit: 2,
        })
    };
    let initial = suggestions(&[]);
    assert_eq!(initial.len(), 2);
    let run = |suggestion| {
        let started = fixture.run(suggestion).unwrap();
        assert_eq!(until_exit(&started.running).2, ExitStatus::Code(0));
        started.history.unwrap();
    };
    run(&initial[1]);
    let promoted = suggestions(&fixture.history.entries());
    assert_eq!(promoted[0].source, Source::Recent);
    assert_eq!(promoted[0].target, initial[1].target);
    assert_eq!(promoted[1].source, Source::Script);
    run(&initial[0]);
    run(&initial[1]);
    fixture.pids.assert_gone(3);

    let history = fixture.history.entries();
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].count, 2);
    assert_eq!(history[1].count, 1);
    assert!(
        suggestions(&history)
            .iter()
            .all(|item| item.source == Source::Recent)
    );
}

#[test]
fn history_keeps_a_command_and_configuration_with_the_same_label() {
    let mut fixture = Fixture::new();
    fixture.approve();
    let typed = typed(&fixture, "printf command");
    let configured = config_suggestion(
        &fixture,
        RunConfiguration {
            name: typed.display.clone(),
            ..command(&fixture, &fixture.member, "printf config")
        },
    );
    for (suggestion, expected) in [(&typed, &b"command"[..]), (&configured, &b"config"[..])] {
        let started = fixture.run(suggestion).unwrap();
        let (stdout, _, status) = until_exit(&started.running);
        assert_eq!(status, ExitStatus::Code(0));
        assert_eq!(stdout, expected);
        started.history.unwrap();
    }
    fixture.pids.assert_gone(2);
    let entries = fixture.history.entries();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].kind, EntryKind::Config);
    assert_eq!(entries[1].kind, EntryKind::Command);
    assert!(entries.iter().all(|entry| entry.count == 1));
}

#[test]
fn legacy_script_history_loads_and_gains_a_package_identity_after_a_run() {
    let mut fixture = Fixture::new();
    fixture.approve();
    fixture.install_manager("exec /usr/bin/true");
    let root_hash = sha2::Sha256::digest(fixture.project.as_os_str().as_encoded_bytes());
    let file = fixture
        .app_support
        .join(format!("run-anything/v1/{root_hash:x}.json"));
    fs::write(
        &file,
        r#"{"version":1,"entries":[{"line":"pnpm run dev (site)","kind":"script","last_run_ms":7,"count":4}]}"#,
    )
    .unwrap();

    let history = fixture.history.entries();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].last_run_ms, 7);
    assert_eq!(history[0].count, 4);
    let catalog = Catalog::discover(&fixture.project).unwrap();
    let suggestions = suggest(&Query {
        line: SCRIPT,
        catalog: &catalog,
        configurations: &[],
        history: &history,
        limit: 1,
    });
    assert_eq!(suggestions[0].source, Source::Recent);
    let started = fixture.run(&suggestions[0]).unwrap();
    assert_eq!(until_exit(&started.running).2, ExitStatus::Code(0));
    fixture.pids.assert_gone(1);
    started.history.unwrap();

    let upgraded = fixture.history.entries();
    assert_eq!(upgraded.len(), 1);
    assert_eq!(upgraded[0].count, 5);
    let json: serde_json::Value = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
    assert_eq!(json["entries"][0]["package_dir"], "member");
}

#[test]
fn does_not_record_a_failed_spawn() {
    let mut fixture = Fixture::new();
    fixture.approve();
    let suggestion = fixture.suggestion(SCRIPT);
    assert!(matches!(
        fixture.run(&suggestion),
        Err(ExecuteError::Script(RunError::ManagerNotFound(
            PackageManager::Pnpm
        )))
    ));
    let invalid = typed(&fixture, "printf '\0'");
    assert!(matches!(
        fixture.run(&invalid),
        Err(ExecuteError::Process(ProcessError::Spawn(_)))
    ));
    history_unwritten(&fixture);
    fixture.pids.assert_gone(0);
}

#[test]
fn returns_the_process_when_history_cannot_be_written() {
    let mut fixture = Fixture::new();
    fixture.approve();
    let directory = fixture.app_support.join("run-anything/v1");
    fs::remove_dir(&directory).unwrap();
    fs::write(directory, "not a directory").unwrap();
    let suggestion = typed(&fixture, "printf running");
    let started = fixture.run(&suggestion).unwrap();
    assert!(started.history.is_err());
    let (stdout, _, status) = until_exit(&started.running);
    assert_eq!(status, ExitStatus::Code(0));
    assert_eq!(stdout, b"running");
    fixture.pids.assert_gone(1);
}

#[test]
fn killing_a_run_reaps_the_whole_group() {
    let mut fixture = Fixture::new();
    fixture.approve();
    let mark_child = fixture.pids.mark_pid("$child");
    fixture.install_manager(&format!(
        r#"/bin/sleep 60 &
child=$!
trap 'wait "$child"; exit 143' TERM
{mark_child}
wait "$child""#
    ));
    let suggestion = fixture.suggestion(SCRIPT);
    let started = fixture.run(&suggestion).unwrap();
    fixture.pids.expect_process();
    let pids = fixture.pids.wait_for_pids(2);
    assert_ne!(pids[0], pids[1]);
    assert!(started.running.killer().kill());
    assert_ne!(until_exit(&started.running).2, ExitStatus::Code(0));
    fixture.pids.assert_gone(2);
}

#[test]
fn dropping_a_run_kills_a_shell_command() {
    let mut fixture = Fixture::new();
    fixture.approve();
    let raw = format!(" {}; exec /bin/sleep 60", fixture.pids.mark());
    let suggestion = fixture.suggestion(&raw);
    let request = ExecuteRequest {
        history: None,
        ..fixture.request(&suggestion)
    };
    let started = execute(&request, &fixture.trust).unwrap();
    fixture.pids.expect_process();
    let pids = fixture.pids.wait_for_pids(1);
    assert_eq!(unsafe { libc::kill(pids[0], 0) }, 0);
    drop(started.running);
    fixture.pids.assert_gone(1);
    history_unwritten(&fixture);
}

#[test]
fn skips_history_for_a_leading_space_through_suggest_and_execute() {
    let mut fixture = Fixture::new();
    fixture.approve();
    let raw = format!(" {}; printf private", fixture.pids.mark());
    let suggestion = fixture.suggestion(&raw);
    let started = fixture.run(&suggestion).unwrap();
    let (stdout, _, status) = until_exit(&started.running);
    fixture.pids.assert_gone(1);
    assert_eq!(status, ExitStatus::Code(0));
    assert_eq!(stdout, b"private");
    started.history.unwrap();
    history_unwritten(&fixture);
}

#[test]
fn refuses_history_opened_for_another_project_before_spawn() {
    let mut fixture = Fixture::new();
    fixture.approve();
    let other = fixture.project.with_file_name("other");
    fs::create_dir(&other).unwrap();
    let history = History::open(&fixture.app_support, &other).unwrap();
    let suggestion = typed(&fixture, "printf unexpected");
    let request = ExecuteRequest {
        history: Some(&history),
        ..fixture.request(&suggestion)
    };
    let result = execute(&request, &fixture.trust);
    if let Ok(started) = &result {
        fixture.pids.expect_process();
        until_exit(&started.running);
        fixture.pids.assert_gone(1);
    }
    assert!(matches!(result, Err(ExecuteError::HistoryRootMismatch)));
    history_unwritten(&fixture);
    fixture.pids.assert_gone(0);
}

#[test]
fn refuses_a_root_removed_after_suggesting_and_a_file_as_directory() {
    let mut fixture = Fixture::new();
    fixture.approve();
    let file = fixture.project.join("notes.txt");
    fs::write(&file, "not a directory").unwrap();
    let config = command(&fixture, &file, "printf unexpected");
    let suggestion = config_suggestion(&fixture, config);
    assert!(matches!(
        fixture.run(&suggestion),
        Err(ExecuteError::OutsideProject)
    ));

    let typed = typed(&fixture, "printf unexpected");
    fs::remove_dir_all(&fixture.project).unwrap();
    assert!(matches!(fixture.run(&typed), Err(ExecuteError::Untrusted)));
    assert!(fixture.history.entries().is_empty());
    fixture.pids.assert_gone(0);
}

#[test]
fn execute_with_env_sets_the_variable_for_a_command() {
    let mut fixture = Fixture::new();
    fixture.approve();
    let suggestion = typed(&fixture, r#"printf '%s\n%s' "$FORCE_COLOR" "$PATH""#);
    let request = fixture.request(&suggestion);
    let started = execute_with_env(
        &request,
        &[
            ("FORCE_COLOR".into(), "1".into()),
            ("PATH".into(), "/missing".into()),
        ],
        &fixture.trust,
    )
    .unwrap();
    fixture.pids.expect_process();
    let (stdout, _, status) = until_exit(&started.running);
    assert_eq!(status, ExitStatus::Code(0));
    assert_eq!(
        stdout,
        [b"1\n", request.path_env.as_encoded_bytes()].concat()
    );
    fixture.pids.assert_gone(1);
}

#[test]
fn dropping_an_env_command_kills_its_group() {
    let mut fixture = Fixture::new();
    fixture.approve();
    let child_marker = fixture.pids.mark_pid("$child");
    let suggestion = typed(
        &fixture,
        &format!(
            r#"trap 'wait "$child"; exit 143' TERM; /bin/sleep 60 & child=$!; {child_marker}; wait "$child""#
        ),
    );
    let started = execute_with_env(
        &fixture.request(&suggestion),
        &[("FORCE_COLOR".into(), "1".into())],
        &fixture.trust,
    )
    .unwrap();
    fixture.pids.expect_process();
    fixture.pids.expect_process();
    let pids = fixture.pids.wait_for_pids(2);
    assert_ne!(pids[0], pids[1]);
    drop(started.running);
    fixture.pids.assert_gone(2);
}

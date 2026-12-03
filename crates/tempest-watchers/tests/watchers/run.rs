use super::*;
use std::{thread, time::Instant};

#[test]
fn matching_change_runs_the_tool_with_expanded_arguments() {
    let project = Project::new();
    project.rule(r#""args":["--file=$FilePath$"],"#);
    project.tool(r#"printf '%s\n' "$1""#);
    let file = project.file("src/check.ts", "");
    let (watchers, tx) = project.watch();
    changes(&tx, &["src/check.ts"]);
    assert_eq!(started(&watchers), Some(file.clone()));
    assert_eq!(stdout(&watchers), format!("--file={}\n", file.display()));
}

#[test]
fn non_matching_change_does_not_run() {
    let project = Project::new();
    project.rules(r#"{"name":"check","program":"tool","files":["*.ts"],"debounce_ms":0}"#);
    project.tool("exit 0");
    project.file("nested/check.ts", "");
    let (watchers, tx) = project.watch();
    changes(&tx, &["nested/check.ts"]);
    assert_quiet(&watchers);
}

#[test]
fn excluded_file_does_not_run() {
    let project = Project::new();
    project.rule(r#""exclude":["generated/**"],"#);
    project.tool("exit 0");
    project.file("generated/check.ts", "");
    let (watchers, tx) = project.watch();
    changes(&tx, &["generated/check.ts"]);
    assert_quiet(&watchers);
}

#[test]
fn removed_file_does_not_run() {
    let project = Project::new();
    project.rule("");
    project.tool("exit 0");
    let file = project.file("check.ts", "");
    let (watchers, tx) = project.watch();
    fs::remove_file(file).unwrap();
    send_changes(&tx, ChangeKind::Removed, &["check.ts"]);
    assert_quiet(&watchers);
}

#[test]
fn disabled_in_config_rule_does_not_run() {
    let project = Project::new();
    project.rule(r#""enabled":false,"#);
    project.tool("exit 0");
    project.file("check.ts", "");
    let (watchers, tx) = project.watch();
    watchers.enable("check");
    changes(&tx, &["check.ts"]);
    assert_quiet(&watchers);
}

#[test]
fn rule_with_a_file_macro_runs_once_per_file() {
    let project = Project::new();
    project.rule(r#""cwd":"$FileDir$","#);
    project.tool("pwd -P");
    let a = project.file("a/check.ts", "");
    let b = project.file("b/check.ts", "");
    let (watchers, tx) = project.watch();
    changes(&tx, &["a/check.ts", "b/check.ts"]);
    let mut seen = Vec::new();
    for _ in 0..2 {
        let file = started(&watchers).unwrap();
        assert_eq!(
            stdout(&watchers).trim_end(),
            file.parent().unwrap().to_str().unwrap()
        );
        seen.push(file);
    }
    seen.sort();
    assert_eq!(seen, [a, b]);
    assert_quiet(&watchers);
}

#[test]
fn rule_without_a_file_macro_runs_once_per_batch() {
    let project = Project::new();
    project.rule("");
    project.tool("exit 0");
    project.file("a.ts", "");
    project.file("b.ts", "");
    let (watchers, tx) = project.watch();
    changes(&tx, &["a.ts", "b.ts"]);
    assert_eq!(started(&watchers), None);
    assert_eq!(finished(&watchers).0, Some(ExitStatus::Code(0)));
    assert_quiet(&watchers);
}

#[test]
fn changes_within_the_debounce_window_run_once() {
    let project = Project::new();
    project.rule(r#""args":["$FilePath$"],"debounce_ms":200,"#);
    project.tool("exit 0");
    let file = project.file("check.ts", "");
    let (watchers, tx) = project.watch();
    changes(&tx, &["check.ts"]);
    barrier(&watchers, &tx);
    let last_change = Instant::now();
    changes(&tx, &["check.ts"]);
    assert_eq!(started(&watchers), Some(file));
    assert!(last_change.elapsed() >= Duration::from_millis(200));
    assert_eq!(finished(&watchers).0, Some(ExitStatus::Code(0)));
    assert_quiet(&watchers);
}

fn barrier(watchers: &Watchers, tx: &Sender<ProjectEvent>) {
    tx.send(ProjectEvent::Rescan).unwrap();
    assert!(matches!(
        receive(watchers),
        WatcherEvent::RulesReloaded(Ok(1))
    ));
}

#[test]
fn changes_during_a_run_cause_exactly_one_rerun() {
    let project = Project::new();
    project.rule(r#""debounce_ms":0,"#);
    project.tool(
        r#"
if [ -f ran ]; then
    release=release-rerun
else
    : > ran
    release=release-first
fi
printf '%s\n' "$release"
while [ ! -f "$release" ]; do /bin/sleep 0.01; done
"#,
    );
    project.file("a.ts", "");
    let (watchers, tx) = project.watch();
    changes(&tx, &["a.ts"]);
    assert_eq!(started(&watchers), None);
    assert!(
        matches!(receive(&watchers), WatcherEvent::Output { bytes, .. } if bytes == b"release-first\n")
    );
    project.file("b.ts", "first change");
    changes(&tx, &["b.ts"]);
    project.file("c.ts", "second change");
    changes(&tx, &["c.ts"]);
    barrier(&watchers, &tx);
    project.file("release-first", "");
    assert_eq!(finished(&watchers).0, Some(ExitStatus::Code(0)));
    assert_eq!(started(&watchers), None);
    assert!(
        matches!(receive(&watchers), WatcherEvent::Output { bytes, .. } if bytes == b"release-rerun\n")
    );
    project.file("c.ts", "change during rerun");
    changes(&tx, &["c.ts"]);
    barrier(&watchers, &tx);
    project.file("release-rerun", "");
    assert_eq!(finished(&watchers).0, Some(ExitStatus::Code(0)));
    assert_quiet(&watchers);
}

#[test]
fn tool_runs_in_the_configured_cwd() {
    let project = Project::new();
    project.rules(&rule("check", "bin/tool", r#""cwd":"tools", "#));
    project.tool(r#"printf '%s\n' "$PWD" "$PATH""#);
    project.file("tools/check.ts", "");
    let (watchers, tx) = project.watch();
    changes(&tx, &["tools/check.ts"]);
    assert_eq!(started(&watchers), None);
    assert_eq!(
        stdout(&watchers),
        format!(
            "{}\n{}\n",
            project.root.join("tools").display(),
            project.path_env().display()
        )
    );
}

#[test]
fn stdout_and_stderr_lines_become_problems() {
    let project = Project::new();
    project.rule(&filter(FILTER));
    project.tool("printf 'out.ts:1:2: stdout\\n'\nprintf 'err.ts:3:4: stderr\\n' >&2");
    project.file("check.ts", "");
    let (watchers, tx) = project.watch();
    changes(&tx, &["check.ts"]);
    assert_eq!(started(&watchers), None);
    let (status, mut problems) = finished(&watchers);
    problems.sort_by_key(|problem| problem.line);
    assert_eq!(status, Some(ExitStatus::Code(0)));
    assert_eq!(
        problems,
        [
            Problem {
                path: project.root.join("out.ts"),
                line: 1,
                column: Some(2),
                message: "stdout".into()
            },
            Problem {
                path: project.root.join("err.ts"),
                line: 3,
                column: Some(4),
                message: "stderr".into()
            },
        ]
    );
}

#[test]
fn dropping_watchers_terminates_a_running_tool() {
    let project = Project::new();
    project.rule("");
    project.tool(
        r#"
/bin/sh -c 'trap "printf killed > terminated; exit" TERM
    : > child-ready
    while [ ! -f release ]; do /bin/sleep 0.01; done' &
child=$!
trap 'wait "$child"; exit' TERM
while [ ! -f child-ready ]; do /bin/sleep 0.01; done
printf 'ready\n'
wait
"#,
    );
    project.file("check.ts", "");
    let (watchers, tx) = project.watch();
    changes(&tx, &["check.ts"]);
    assert_eq!(started(&watchers), None);
    assert!(
        matches!(receive(&watchers), WatcherEvent::Output { bytes, .. } if bytes == b"ready\n")
    );
    drop(watchers);
    let deadline = Instant::now() + DEADLINE;
    let terminated = project.root.join("terminated");
    while Instant::now() < deadline {
        if fs::read_to_string(&terminated).is_ok_and(|contents| contents == "killed") {
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
    project.file("release", "");
    panic!("dropping Watchers did not terminate the tool's child process");
}

#[test]
fn saving_a_file_runs_the_tool_on_the_updated_contents() {
    let project = Project::new();
    project.rule(r#""args":["$FileName$"],"#);
    project.tool(r#"printf '%s: ' "$1"; /bin/cat "$1""#);
    let file = project.file("saved.ts", "before\n");
    let (watchers, tx) = project.watch();

    fs::write(&file, "after\n").unwrap();
    changes(&tx, &["saved.ts"]);
    assert_eq!(started(&watchers), Some(file));
    assert_eq!(stdout(&watchers), "saved.ts: after\n");
}

#[test]
#[ignore = "waits for real FSEvents delivery; run scripts/test-native-watch.sh"]
fn native_project_event_starts_the_tool() {
    let project = Project::new();
    project.rule(r#""args":["$FilePath$"],"#);
    project.tool("exit 0");

    let deadline = Instant::now() + Duration::from_secs(30);
    let root = project.root.clone();
    let trust = TrustStore::load(project.trust.directory());
    let path_env = project.path_env();
    let (ready, setup) = mpsc::channel();
    thread::spawn(move || {
        let _ = ready.send(Watchers::start(&root, &trust, path_env.as_os_str()));
    });
    let watchers = setup
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .expect("native watcher registration")
        .unwrap();

    let file = project.file("native.ts", "export {};");
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(
            !remaining.is_zero(),
            "tool did not start for the native event"
        );
        match watchers
            .events()
            .recv_timeout(remaining)
            .expect("tool did not start for the native event")
        {
            WatcherEvent::Started {
                rule,
                file: changed,
                paths,
            } => {
                assert_eq!(rule, "check");
                assert_eq!(paths, [file.strip_prefix(&project.root).unwrap()]);
                assert_eq!(changed, Some(file));
                break;
            }
            WatcherEvent::RulesReloaded(Ok(1)) => {}
            other => panic!("unexpected watcher event: {other:?}"),
        }
    }
}

#[test]
fn save_in_an_ignore_rescan_batch_still_runs_the_tool() {
    let project = Project::new();
    project.rule(r#""args":["$FileName$"],"#);
    project.tool(r#"printf '%s\n' "$1""#);
    let file = project.file("src/a.ts", "before");
    let ignore = project.file(".gitignore", ".gitignore\n");
    let (watchers, tx) = project.watch();

    fs::write(ignore, ".gitignore\n*.tmp\n").unwrap();
    fs::write(&file, "after").unwrap();
    tx.send(ProjectEvent::Rescan).unwrap();
    changes(&tx, &["src/a.ts"]);
    assert!(matches!(
        receive(&watchers),
        WatcherEvent::RulesReloaded(Ok(1))
    ));
    assert_eq!(started(&watchers), Some(file));
    assert_eq!(stdout(&watchers), "a.ts\n");
}

#[test]
fn moving_a_directory_into_the_project_runs_the_tool_for_included_files() {
    let project = Project::new();
    project.rule(r#""args":["$FileName$"],"#);
    project.tool(r#"printf '%s\n' "$1""#);
    project.file(".gitignore", "ignored/\n");
    let outside = project.root.with_file_name("outside");
    fs::create_dir_all(outside.join("ignored")).unwrap();
    fs::write(outside.join("a.ts"), "").unwrap();
    fs::write(outside.join("ignored/b.ts"), "").unwrap();
    let (watchers, tx) = project.watch();

    let moved = project.root.join("lib");
    for _ in 0..2 {
        fs::rename(&outside, &moved).unwrap();
        barrier(&watchers, &tx);
        changes(&tx, &["lib/a.ts"]);
        assert_eq!(started(&watchers), Some(moved.join("a.ts")));
        assert_eq!(stdout(&watchers), "a.ts\n");
        assert_quiet(&watchers);

        fs::rename(&moved, &outside).unwrap();
        barrier(&watchers, &tx);
        send_changes(&tx, ChangeKind::Removed, &["lib"]);
    }
}

#[test]
fn tool_that_rewrites_its_input_does_not_retrigger() {
    let project = Project::new();
    project.rule(r#""args":["$FilePath$"],"#);
    project.tool(r#"printf '!' >> "$1""#);
    let file = project.file("check.ts", "text");
    let (watchers, tx) = project.watch();
    changes(&tx, &["check.ts"]);
    successful_run(&watchers);
    assert_eq!(fs::read_to_string(&file).unwrap(), "text!");
    changes(&tx, &["check.ts"]);
    assert_quiet(&watchers);
    assert_eq!(fs::read_to_string(&file).unwrap(), "text!");
}

#[test]
fn user_edit_after_a_tool_rewrite_still_triggers() {
    let project = Project::new();
    project.rule(r#""args":["$FilePath$"],"#);
    project.tool(r#"printf '!' >> "$1""#);
    let file = project.file("check.ts", "text");
    let (watchers, tx) = project.watch();
    changes(&tx, &["check.ts"]);
    successful_run(&watchers);
    let modified = file.metadata().unwrap().modified().unwrap();
    fs::write(&file, "edit!").unwrap();
    fs::File::open(&file)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    assert_eq!(file.metadata().unwrap().modified().unwrap(), modified);
    changes(&tx, &["check.ts"]);
    successful_run(&watchers);
    assert_eq!(fs::read_to_string(&file).unwrap(), "edit!!");
}

#[test]
fn shutdown_terminates_remaining_tools_while_a_reload_reaps_retired_tools() {
    let project = Project::new();
    let retired = rule("retired", "tool", r#""args":["retired"],"debounce_ms":0"#);
    let retained = rule("retained", "tool", r#""args":["retained"],"debounce_ms":0"#);
    project.rules(&format!("{retired},{retained}"));
    project.tool(
        r#"trap ': > "$1.term"' TERM
           printf 'ready\n'
           while :; do /bin/sleep 0.05; done"#,
    );
    let (watchers, tx) = project.watch();
    changes(&tx, &["check.ts"]);
    let mut ready = 0;
    while ready < 2 {
        if matches!(receive(&watchers), WatcherEvent::Output { bytes, .. } if bytes == b"ready\n") {
            ready += 1;
        }
    }

    project.rules(&retained);
    changes(&tx, &[".tempest/watchers.json"]);
    let start = Instant::now();
    while !project.root.join("retired.term").is_file() {
        assert!(start.elapsed() < DEADLINE, "reload did not stop its tool");
        thread::sleep(Duration::from_millis(10));
    }
    let shutdown = Instant::now();
    drop(watchers);
    assert!(project.root.join("retained.term").is_file());
    assert!(
        shutdown.elapsed() < Duration::from_secs(3),
        "shutdown waited through both termination grace periods"
    );
}

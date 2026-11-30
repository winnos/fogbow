//! Node arguments of the tsserver processes launched by the pinned wrapper.
#![cfg(target_os = "macos")]

use std::{fs, process::Command as ProcessCommand, time::Duration};
use tempest_lsp::{lifecycle::State, memory::group_members};
use tempest_project::DocumentKey;
use tempest_text::Buffer;
use tempest_ui::state::lsp::{Command, Environment, Event, Session};

#[path = "support/pinned_typescript.rs"]
mod pinned_typescript;
#[path = "support/process_groups.rs"]
mod process_groups;
use pinned_typescript::{Fixture, pinned_fixture};
use process_groups::assert_process_groups_stopped;

fn argv(pid: u32) -> Option<String> {
    let result = ProcessCommand::new("/bin/ps")
        .args(["-ww", "-o", "args=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    result
        .status
        .success()
        .then(|| String::from_utf8(result.stdout).unwrap().trim().to_owned())
}

fn server_argv(memory_mb: u32) -> (String, String, Vec<String>) {
    let fixture = Fixture::new(false);
    let root = fixture.0.path().canonicalize().unwrap();
    fs::write(
        root.join("tsconfig.json"),
        r#"{"typeAcquisition":{"enable":false}}"#,
    )
    .unwrap();
    let source = "export const value: number = 'wrong type';\n";
    let path = root.join("probe.ts");
    fs::write(&path, source).unwrap();
    let key = DocumentKey::new(&path).unwrap();
    let (leader, members) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let (session, mut events) = Session::start_with_tsdk(
                root,
                true,
                Environment {
                    log: None,
                    memory_mb,
                    ..Environment::default()
                },
                Some(pinned_fixture().join("node_modules/typescript/lib")),
            );
            session.send(Command::Open {
                key: key.clone(),
                language: "typescript".into(),
                buffer: Buffer::new(source),
                version: 1,
            });
            let captured = tokio::time::timeout(Duration::from_secs(20), async {
                let mut leader = None;
                while let Some(event) = events.recv().await {
                    match event {
                        Event::State {
                            connection: Some(connection),
                            ..
                        } => {
                            leader = Some(connection.process_id);
                        }
                        Event::Diagnostics {
                            key: received,
                            batch,
                            ..
                        } if received == key
                            && batch.diagnostics.iter().any(|d| {
                                d.code.as_ref().and_then(serde_json::Value::as_u64) == Some(2322)
                            }) =>
                        {
                            let leader = leader.expect("Ready before diagnostics");
                            let members: Vec<_> = group_members(leader)
                                .into_iter()
                                .filter_map(|pid| argv(pid).map(|args| (pid, args)))
                                .collect();
                            return Ok((leader, members));
                        }
                        Event::State {
                            state: State::NotFound(error) | State::Stopped(error),
                            ..
                        }
                        | Event::Error(error) => return Err(error),
                        _ => (),
                    }
                }
                Err("server event stream closed".into())
            })
            .await;
            session.shutdown().await;
            let launched = fixture.recorded_pids();
            assert_process_groups_stopped(&launched);
            let (leader, members) = captured
                .expect("pinned diagnostics timed out")
                .expect("pinned server failed");
            assert!(
                launched.contains(&(leader as libc::pid_t)),
                "server {leader} was not launched by the warmed fixture"
            );
            (leader, members)
        });
    let wrapper = members
        .iter()
        .find(|(pid, _)| *pid == leader)
        .map(|(_, args)| args)
        .expect("wrapper in its process group");
    assert!(
        wrapper.contains("real-server") || wrapper.contains("typescript-language-server"),
        "{wrapper}"
    );
    assert!(!wrapper.contains("--max-old-space-size"), "{wrapper}");

    let mut semantic = None;
    let mut syntax = None;
    for (_, args) in &members {
        if !args
            .split_whitespace()
            .any(|arg| arg.ends_with("/tsserver.js"))
        {
            continue;
        }
        let slot = if args.split_whitespace().any(|arg| {
            matches!(arg, "--serverMode" | "--syntaxOnly") || arg.starts_with("--serverMode=")
        }) {
            &mut syntax
        } else {
            &mut semantic
        };
        assert!(
            slot.replace(args.clone()).is_none(),
            "unexpected tsserver: {args}"
        );
    }
    (
        semantic.unwrap_or_else(|| panic!("semantic server missing from {members:?}")),
        syntax.unwrap_or_else(|| panic!("syntax server missing from {members:?}")),
        members.into_iter().map(|(_, args)| args).collect(),
    )
}

#[test]
fn the_limit_reaches_the_semantic_tsserver_as_a_node_flag() {
    let (semantic, syntax, _) = server_argv(1234);
    eprintln!("1234 MB semantic argv: {semantic}");
    eprintln!("1234 MB syntax argv: {syntax}");
    assert!(
        semantic
            .split_whitespace()
            .any(|arg| arg == "--max-old-space-size=1234"),
        "{semantic}"
    );
}

#[test]
fn auto_passes_no_heap_flag() {
    let (semantic, syntax, members) = server_argv(0);
    eprintln!("Auto semantic argv: {semantic}");
    eprintln!("Auto syntax argv: {syntax}");
    assert!(
        members
            .iter()
            .all(|args| !args.contains("--max-old-space-size")),
        "{members:?}"
    );
}

#[test]
fn an_aborted_tsserver_is_reported_with_its_signal_and_the_wrapper_exits() {
    let fixture = Fixture::new(false);
    let root = fixture.0.path().canonicalize().unwrap();
    let log = root.join("trace.jsonl");
    let source = "export const value: number = 'wrong type';\n";
    let path = root.join("probe.ts");
    fs::write(&path, source).unwrap();
    fs::write(
        root.join("tsconfig.json"),
        r#"{"typeAcquisition":{"enable":false}}"#,
    )
    .unwrap();
    let key = DocumentKey::new(&path).unwrap();
    let (first, second) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let (session, mut events) = Session::start_with_tsdk(
                root,
                true,
                Environment {
                    log: Some(log.clone()),
                    memory_mb: 4096,
                    ..Environment::default()
                },
                Some(pinned_fixture().join("node_modules/typescript/lib")),
            );
            session.send(Command::Open {
                key: key.clone(),
                language: "typescript".into(),
                buffer: Buffer::new(source),
                version: 1,
            });
            let result = tokio::time::timeout(Duration::from_secs(20), async {
                let mut first = None;
                let mut aborted = false;
                while let Some(event) = events.recv().await {
                    match event {
                        Event::State {
                            connection: Some(connection),
                            ..
                        } => match connection.generation {
                            1 => first = Some(connection.process_id),
                            2 if aborted => return Ok((first.unwrap(), connection.process_id)),
                            generation => {
                                return Err(format!("unexpected Ready generation {generation}"));
                            }
                        },
                        Event::Diagnostics {
                            key: received,
                            batch,
                            ..
                        } if !aborted
                            && received == key
                            && batch.diagnostics.iter().any(|d| {
                                d.code.as_ref().and_then(serde_json::Value::as_u64) == Some(2322)
                            }) =>
                        {
                            let leader = first.expect("Ready before diagnostics");
                            let pid = group_members(leader)
                                .into_iter()
                                .find(|&pid| {
                                    argv(pid).is_some_and(|args| {
                                        args.split_whitespace()
                                            .any(|arg| arg.ends_with("/tsserver.js"))
                                    })
                                })
                                .expect("a tsserver child in the wrapper's group");
                            assert_eq!(
                                unsafe { libc::kill(pid as libc::pid_t, libc::SIGABRT) },
                                0,
                                "{}",
                                std::io::Error::last_os_error()
                            );
                            aborted = true;
                        }
                        Event::State {
                            state: State::NotFound(error) | State::Stopped(error),
                            ..
                        }
                        | Event::Error(error) => return Err(error),
                        _ => (),
                    }
                }
                Err("server event stream closed".into())
            })
            .await;
            if let Ok(Ok((first, _))) = result {
                assert_process_groups_stopped(&[first as libc::pid_t]);
            }
            session.shutdown().await;
            let launches = fixture.recorded_pids();
            assert_process_groups_stopped(&launches);
            let trace = fs::read_to_string(&log).unwrap();
            let (first, second) = result
                .unwrap_or_else(|_| panic!("wrapper restart timed out\n{trace}"))
                .unwrap_or_else(|error| panic!("wrapper restart failed: {error}\n{trace}"));
            assert_ne!(first, second);
            assert_eq!(launches.len(), 2, "{launches:?}");
            assert!(
                launches.contains(&(first as libc::pid_t))
                    && launches.contains(&(second as libc::pid_t)),
                "{launches:?}"
            );
            (first, second)
        });
    let trace = fs::read_to_string(log).unwrap();
    let records: Vec<serde_json::Value> = trace
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let stderr: String = records
        .iter()
        .filter_map(|r| r["stderr"].as_str())
        .collect();
    let stderr_exit =
        "tsserver process has exited (exit code: null, signal: SIGABRT). Stopping the server.";
    assert!(
        stderr.contains(stderr_exit),
        "wrapper {first} did not write the pinned exit error\n{trace}"
    );
    let exits: Vec<_> = records
        .iter()
        .filter_map(|r| r["client"].as_str())
        .filter(|line| line.starts_with("server exit:"))
        .collect();
    assert_eq!(
        exits.len(),
        1,
        "wrapper {first}, replacement {second}\n{trace}"
    );
    assert!(
        exits[0].starts_with("server exit: code=null signal=SIGABRT peak_child_mb=")
            && exits[0].ends_with("out_of_memory=false"),
        "{:?}\n{trace}",
        exits[0]
    );
    let log_report = records.iter().any(|r| {
        r["message"]["method"] == "window/logMessage"
            && r["message"]["params"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("[tsserver] Exited. Code:"))
    });
    eprintln!(
        "wrapper {first} exited before replacement {second}: {}",
        exits[0]
    );
    eprintln!("wrapper stderr: {stderr_exit}");
    eprintln!("wrapper exit notification received: {log_report}");
}

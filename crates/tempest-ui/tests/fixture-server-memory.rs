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

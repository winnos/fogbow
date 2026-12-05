#![cfg(target_os = "macos")]

use std::{
    io::{BufRead, BufReader},
    net::{Ipv4Addr, TcpListener, TcpStream},
    process::Command,
};

use tempest_process::{
    ChildPid, SpawnStdin, Spec,
    ports::{scan, tree},
    spawn_clean,
};

const FIXTURE: &str = "TEMPEST_PORTS_FIXTURE";

struct Fixture(Option<ChildPid>);

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(child) = self.0.take() {
            child.kill_group();
            let _ = child.wait();
        }
    }
}

impl Fixture {
    fn id(&self) -> u32 {
        self.0.as_ref().unwrap().id()
    }

    fn start(mode: &str) -> (Self, BufReader<std::fs::File>) {
        let child = spawn_clean(
            &Spec {
                program: std::env::current_exe().unwrap(),
                args: ["--exact", "socket_fixture", "--nocapture"]
                    .map(Into::into)
                    .into(),
                cwd: std::env::temp_dir(),
                env: vec![(FIXTURE.into(), mode.into())],
                env_remove: vec![],
            },
            SpawnStdin::Null,
        )
        .unwrap();
        (Self(Some(child.pid)), BufReader::new(child.stdout.into()))
    }
}

fn marker(output: &mut impl BufRead, prefix: &str) -> String {
    let mut line = String::new();
    loop {
        line.clear();
        assert_ne!(output.read_line(&mut line).unwrap(), 0, "missing {prefix}");
        if let Some(value) = line.trim().strip_prefix(prefix) {
            return value.to_owned();
        }
    }
}

fn listener_marker(output: &mut impl BufRead) -> (u32, u16) {
    let ready = marker(output, "listener ");
    let (pid, port) = ready.split_once(' ').unwrap();
    (pid.parse().unwrap(), port.parse().unwrap())
}

fn descendant(mode: &str) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    // Both descendants inherit the test fixture leader's process group.
    command
        .args(["--exact", "socket_fixture", "--nocapture"])
        .env(FIXTURE, mode);
    command
}

#[test]
fn socket_fixture() {
    let Ok(mode) = std::env::var(FIXTURE) else {
        return;
    };
    let _listener;
    let _stream;
    match mode.as_str() {
        "relay" => {
            descendant("listen").spawn().unwrap();
            return;
        }
        "group" => {
            assert!(descendant("relay").status().unwrap().success());
            println!("\nrelay reaped");
        }
        "listen" => {
            _listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            println!(
                "\nlistener {} {}",
                std::process::id(),
                _listener.local_addr().unwrap().port()
            );
        }
        port => {
            _stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port.parse().unwrap())).unwrap();
            println!("\nconnected");
        }
    }
    loop {
        std::thread::park();
    }
}

#[test]
fn direct_child_listener_is_reported_once() {
    let (child, mut output) = Fixture::start("listen");
    let (pid, port) = listener_marker(&mut output);
    assert_eq!(pid, child.id());
    let rows = scan(&[pid, pid]);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!((rows[0].pid, rows[0].port), (pid, port));
    assert_eq!(rows[0].address, Ipv4Addr::LOCALHOST);
    assert!(!rows[0].name.is_empty());
}

#[test]
fn inherited_group_finds_listener_after_its_parent_exits() {
    let (leader, mut output) = Fixture::start("group");
    // Both records can arrive in either order.
    let mut reaped = false;
    let mut listener = None;
    while !reaped || listener.is_none() {
        let mut line = String::new();
        assert_ne!(output.read_line(&mut line).unwrap(), 0);
        if line.trim() == "relay reaped" {
            reaped = true;
        } else if line.trim().starts_with("listener ") {
            listener = Some(listener_marker(&mut line.as_bytes()));
        }
    }
    let (pid, port) = listener.unwrap();
    assert_ne!(pid, leader.id());
    let rows = scan(&[leader.id()]);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!((rows[0].pid, rows[0].port), (pid, port));
    assert!(tree(&[pid]).is_empty(), "a non-child is not a root");
    assert!(scan(&[pid]).is_empty());
}

#[test]
fn connected_child_socket_is_not_a_listener() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let (child, mut output) = Fixture::start(&listener.local_addr().unwrap().port().to_string());
    marker(&mut output, "connected");
    let _connection = listener.accept().unwrap();
    assert_eq!(tree(&[child.id()]), [child.id()]);
    assert!(scan(&[child.id()]).is_empty());
}

#[test]
fn dead_and_own_roots_are_ignored() {
    let (child, mut output) = Fixture::start("listen");
    let (pid, _) = listener_marker(&mut output);
    drop(child);
    assert!(tree(&[pid, std::process::id(), 0, u32::MAX]).is_empty());
    assert!(scan(&[pid]).is_empty());
}

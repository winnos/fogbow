#![cfg(target_os = "macos")]

use std::{
    io::{BufRead, BufReader},
    net::{Ipv4Addr, TcpListener, TcpStream},
    os::unix::process::CommandExt,
    process::{Command, Stdio},
};

use tempest_process::{
    ChildPid, SpawnStdin, Spec,
    ports::{listeners, scan, tree},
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
        "parent" => {
            descendant("listen").spawn().unwrap();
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

#[test]
fn a_grandchild_is_found_through_its_parent_without_widening_to_a_shared_group() {
    // The root joins the leader's group, so the leader is not part of the root's tree.
    let (leader, mut leader_output) = Fixture::start("listen");
    let (_, leader_port) = listener_marker(&mut leader_output);
    let mut root = descendant("parent")
        .process_group(leader.id() as i32)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut output = BufReader::new(root.stdout.take().unwrap());
    let (grandchild, port) = listener_marker(&mut output);
    assert_ne!(grandchild, root.id());

    assert_eq!(tree(&[root.id()]), [root.id(), grandchild]);
    let rows = scan(&[root.id()]);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!((rows[0].pid, rows[0].port), (grandchild, port));
    assert!(rows.iter().all(|row| row.port != leader_port), "{rows:?}");

    drop(leader);
    let _ = root.wait();
}

#[test]
fn unreadable_and_dead_pids_do_not_hide_a_later_listener() {
    let (dead, mut dead_output) = Fixture::start("listen");
    let (dead_pid, _) = listener_marker(&mut dead_output);
    drop(dead);
    let (child, mut output) = Fixture::start("listen");
    let (pid, port) = listener_marker(&mut output);
    assert_eq!(pid, child.id());
    // launchd refuses descriptor inspection to an unprivileged process (EPERM).
    // SAFETY: A null buffer asks only for the required size.
    let launchd =
        unsafe { libc::proc_pidinfo(1, libc::PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0) };
    assert!(
        launchd <= 0,
        "pid 1 descriptors are readable; run unprivileged"
    );

    let rows = listeners(&[1, dead_pid, pid]);
    assert_eq!(
        rows.iter()
            .map(|row| (row.pid, row.port))
            .collect::<Vec<_>>(),
        [(pid, port)]
    );
    assert_eq!(tree(&[dead_pid, 1, pid]), [pid]);
}

#![cfg(unix)]

use std::{
    ffi::OsStr,
    fs,
    future::Future,
    io,
    os::unix::{
        fs::{PermissionsExt, symlink},
        process::ExitStatusExt,
    },
    path::{Path, PathBuf},
    pin::pin,
    task::Poll,
    time::Duration,
};

use tempest_agent::process::{AgentProcess, STDERR_TAIL_BYTES, SpawnError};
use tempest_project::TrustStore;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    runtime::Builder,
    time::{sleep, timeout},
};

const DEADLINE: Duration = Duration::from_secs(10);
const PATH: &str = "/usr/bin:/bin";

struct Fake {
    _dir: tempfile::TempDir,
    canonical_root: PathBuf,
    root: PathBuf,
    trust: PathBuf,
    log: PathBuf,
}

impl Fake {
    fn new(body: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let canonical_root = dir.path().canonicalize().unwrap().join("project");
        fs::create_dir(&canonical_root).unwrap();
        let root = dir.path().join("linked-project");
        symlink(&canonical_root, &root).unwrap();
        let trust = dir.path().join("support");
        let log = dir.path().join("events");
        let script = canonical_root.join("agent");
        fs::write(
            &script,
            format!(
                r#"#!/usr/bin/python3
import os, pathlib, signal, subprocess, sys
events = pathlib.Path(sys.argv[1])
def log(event):
    with events.open('a') as out:
        out.write(event + '\n')
{body}
"#
            ),
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        Self {
            _dir: dir,
            canonical_root,
            root,
            trust,
            log,
        }
    }

    fn spawn(&self) -> Result<AgentProcess, SpawnError> {
        AgentProcess::spawn(
            &self.root,
            &self.trust,
            Path::new("./agent"),
            vec![self.log.clone().into_os_string()],
            OsStr::new(PATH),
        )
    }

    fn spawn_trusted(&self) -> AgentProcess {
        TrustStore::load(&self.trust).trust(&self.root).unwrap();
        self.spawn().unwrap()
    }

    fn log(&self) -> String {
        fs::read_to_string(&self.log).unwrap_or_default()
    }

    async fn wait_for_log(&self, line: &str) {
        bounded(async {
            while !self.log().lines().any(|event| event == line) {
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
    }
}

fn run(test: impl Future<Output = ()>) {
    Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(test);
}

async fn bounded<T>(future: impl Future<Output = T>) -> T {
    timeout(DEADLINE, future)
        .await
        .expect("agent test timed out")
}

fn is_gone(pid: u32) -> bool {
    let present = unsafe { libc::kill(pid as libc::pid_t, 0) } == 0;
    !present && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

async fn wait_until_gone(pid: u32) {
    bounded(async {
        while !is_gone(pid) {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
}

#[test]
fn close_session_uses_eof_and_preserves_piped_io() {
    run(async {
        let fake = Fake::new(
            r#"
signal.signal(signal.SIGTERM, lambda *_: log('term'))
log('ready')
first = sys.stdin.readline().strip()
print(first, flush=True)
log(os.getcwd())
log(os.environ['PATH'])
sys.stdin.buffer.read()
log('eof')
"#,
        );
        let mut agent = fake.spawn_trusted();
        let pid = agent.id().unwrap();
        fake.wait_for_log("ready").await;
        bounded(agent.stdin.as_mut().unwrap().write_all(b"ping\n"))
            .await
            .unwrap();
        let mut reply = [0; 5];
        bounded(agent.stdout.as_mut().unwrap().read_exact(&mut reply))
            .await
            .unwrap();
        assert_eq!(&reply, b"ping\n");
        assert!(bounded(agent.shutdown()).await.unwrap().success());
        wait_until_gone(pid).await;
        assert_eq!(
            fake.log(),
            format!("ready\n{}\n{PATH}\neof\n", fake.canonical_root.display()),
        );
    });
}

#[test]
fn sends_term_then_kills_and_reaps_an_agent_that_ignores_it() {
    run(async {
        let fake = Fake::new(
            r#"
signal.signal(signal.SIGTERM, lambda *_: log('term'))
signal.pthread_sigmask(signal.SIG_BLOCK, {signal.SIGTERM})
log('ready')
sys.stdin.buffer.read()
log('eof')
signal.pthread_sigmask(signal.SIG_UNBLOCK, {signal.SIGTERM})
while True:
    signal.pause()
"#,
        );
        let mut agent = fake.spawn_trusted();
        let pid = agent.id().unwrap();
        fake.wait_for_log("ready").await;
        let status = bounded(agent.shutdown()).await.unwrap();
        wait_until_gone(pid).await;
        assert_eq!(status.signal(), Some(libc::SIGKILL));
        assert_eq!(fake.log(), "ready\neof\nterm\n");
    });
}

#[test]
fn quit_or_switch_sends_term_before_awaiting_exit() {
    run(async {
        let fake = Fake::new(
            r#"
def term(*_):
    log('term')
    sys.exit(7)
signal.signal(signal.SIGTERM, term)
log('ready')
while True:
    signal.pause()
"#,
        );
        let mut agent = fake.spawn_trusted();
        let pid = agent.id().unwrap();
        fake.wait_for_log("ready").await;
        let mut quit = pin!(agent.shutdown_now());
        let status = match futures::poll!(&mut quit) {
            Poll::Ready(result) => result.unwrap(),
            Poll::Pending => {
                // Observe the signal without polling the shutdown future again.
                fake.wait_for_log("term").await;
                bounded(quit).await.unwrap()
            }
        };
        wait_until_gone(pid).await;
        assert_eq!(status.code(), Some(7));
        assert_eq!(fake.log(), "ready\nterm\n");
    });
}

#[test]
fn shutdown_cleans_up_the_group_even_when_the_leader_exits_on_eof() {
    run(async {
        let fake = Fake::new(
            r#"
child = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)'])
print(child.pid, flush=True)
sys.stdin.buffer.read()
"#,
        );
        let mut agent = fake.spawn_trusted();
        let leader = agent.id().unwrap();
        let mut stdout = BufReader::new(agent.stdout.as_mut().unwrap());
        let mut child = String::new();
        bounded(stdout.read_line(&mut child)).await.unwrap();
        let child = child.trim().parse().unwrap();
        assert!(!is_gone(child));
        assert!(bounded(agent.shutdown()).await.unwrap().success());
        wait_until_gone(leader).await;
        wait_until_gone(child).await;
    });
}

#[test]
fn a_revoked_root_is_refused_before_the_fake_runs() {
    run(async {
        let fake = Fake::new("log('executed')");
        let mut store = TrustStore::load(&fake.trust);
        store.trust(&fake.root).unwrap();
        fs::remove_file(fake.trust.join("trust.json")).unwrap();
        assert!(store.is_trusted(&fake.root));
        assert!(matches!(fake.spawn(), Err(SpawnError::Untrusted)));
        assert!(!fake.log.exists());
    });
}

#[test]
fn stderr_keeps_only_the_last_64_kib() {
    run(async {
        let fake = Fake::new(
            "sys.stderr.buffer.write(b'a' * (512 * 1024) + b'b' * (512 * 1024 - 3) + b'end')",
        );
        let mut agent = fake.spawn_trusted();
        assert!(bounded(agent.wait()).await.unwrap().success());
        let tail = agent.stderr_tail();
        assert_eq!(tail.len(), STDERR_TAIL_BYTES);
        assert!(
            tail[..STDERR_TAIL_BYTES - 3]
                .iter()
                .all(|&byte| byte == b'b')
        );
        assert_eq!(&tail[STDERR_TAIL_BYTES - 3..], b"end");
    });
}

#[test]
fn dropping_the_process_kills_and_reaps_it() {
    run(async {
        let fake = Fake::new(
            r#"
log('ready')
while True:
    signal.pause()
"#,
        );
        let agent = fake.spawn_trusted();
        let pid = agent.id().unwrap();
        fake.wait_for_log("ready").await;
        drop(agent);
        wait_until_gone(pid).await;
    });
}

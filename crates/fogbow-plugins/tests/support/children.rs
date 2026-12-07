use std::{
    cell::RefCell,
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

use libc::pid_t;
use tokio::time::{Instant, sleep};

const WAIT: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(20);

pub struct Children {
    expected_leaders: usize,
    expected_children: usize,
    leaders: BTreeSet<pid_t>,
    pid_files: BTreeSet<PathBuf>,
    confirmed_gone: RefCell<BTreeSet<pid_t>>,
}

impl Children {
    pub fn new(expected_leaders: usize, expected_children: usize) -> Self {
        Self {
            expected_leaders,
            expected_children,
            leaders: BTreeSet::new(),
            pid_files: BTreeSet::new(),
            confirmed_gone: RefCell::default(),
        }
    }

    // The spawn must put the leader in its own process group.
    pub fn record_leader(&mut self, pid: u32) {
        let pid = pid_t::try_from(pid).unwrap();
        assert!(pid > 1, "invalid leader PID {pid}");
        assert_eq!(
            unsafe { libc::kill(pid, 0) },
            0,
            "leader {pid} must be alive when recorded"
        );
        self.leaders.insert(pid);
    }

    // Register before spawning so cleanup can read markers even after a test panics.
    pub fn record_pid_file(&mut self, path: impl AsRef<Path>) {
        self.pid_files.insert(path.as_ref().to_owned());
    }

    pub async fn assert_gone(&self) {
        let mut targets = self.leader_targets().collect::<BTreeSet<_>>();
        let mut leaders = 0;
        let mut children = 0;
        for path in &self.pid_files {
            let markers = read_markers(path)
                .unwrap_or_else(|error| panic!("read fixture PID markers at {path:?}: {error}"));
            for line in markers.lines() {
                let (pid, pgid) = parse_marker(line)
                    .unwrap_or_else(|| panic!("invalid fixture PID marker at {path:?}: {line:?}"));
                targets.insert(pid);
                if let Some(pgid) = pgid {
                    targets.insert(-pgid);
                    leaders += 1;
                } else {
                    children += 1;
                }
            }
        }
        // A spawn can be interrupted before the fake starts writing its markers.
        if self.pid_files.is_empty() {
            leaders = self.leaders.len();
        }
        assert_eq!(leaders, self.expected_leaders, "fixture leader count");
        assert_eq!(children, self.expected_children, "fixture child count");

        let deadline = Instant::now() + WAIT;
        loop {
            {
                let mut confirmed = self.confirmed_gone.borrow_mut();
                targets.retain(|pid| {
                    let is_gone = confirmed.contains(pid) || gone(*pid);
                    if is_gone {
                        confirmed.insert(*pid);
                    }
                    !is_gone
                });
            }
            if targets.is_empty() {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "fixture processes survived: {targets:?}"
            );
            sleep(POLL).await;
        }
    }

    fn leader_targets(&self) -> impl Iterator<Item = pid_t> + '_ {
        self.leaders.iter().flat_map(|pid| [*pid, -*pid])
    }
}

impl Drop for Children {
    fn drop(&mut self) {
        let mut targets = self.leader_targets().collect::<BTreeSet<_>>();
        for path in &self.pid_files {
            if let Ok(markers) = read_markers(path) {
                for (pid, pgid) in markers.lines().filter_map(parse_marker) {
                    targets.insert(pid);
                    targets.extend(pgid.map(|pgid| -pgid));
                }
            }
        }
        let confirmed = self.confirmed_gone.get_mut();
        for pid in targets.difference(confirmed).copied() {
            if !gone(pid) {
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
        }
    }
}

fn read_markers(path: &Path) -> io::Result<String> {
    match fs::read_to_string(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        result => result,
    }
}

fn parse_marker(line: &str) -> Option<(pid_t, Option<pid_t>)> {
    fn parse_pid(text: &str) -> Option<pid_t> {
        text.parse().ok().filter(|pid| *pid > 1)
    }

    let mut fields = line.split_whitespace();
    let role = fields.next()?;
    let pid = parse_pid(fields.next()?)?;
    let pgid = match role {
        "leader" => {
            let pgid = parse_pid(fields.next()?)?;
            if pgid == unsafe { libc::getpgrp() } {
                return None;
            }
            Some(pgid)
        }
        "child" => None,
        _ => return None,
    };
    fields.next().is_none().then_some((pid, pgid))
}

fn gone(pid: pid_t) -> bool {
    (unsafe { libc::kill(pid, 0) } == -1)
        && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

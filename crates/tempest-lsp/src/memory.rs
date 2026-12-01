//! Memory of the language server and the processes in its group.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    pub pid: u32,
    pub resident_bytes: u64,
    pub footprint_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sample {
    pub leader: u32,
    pub members: Vec<Member>,
}

impl Sample {
    pub fn total(&self) -> u64 {
        self.members
            .iter()
            .map(|member| member.resident_bytes)
            .sum()
    }

    pub fn largest_child(&self) -> u64 {
        self.members
            .iter()
            .filter(|member| member.pid != self.leader)
            .map(|member| member.resident_bytes.max(member.footprint_bytes))
            .max()
            .unwrap_or(0)
    }
}

#[cfg(target_os = "macos")]
pub fn group_members(pgid: u32) -> Vec<u32> {
    let Ok(pgid) = libc::pid_t::try_from(pgid) else {
        return Vec::new();
    };
    if pgid == 0 {
        return Vec::new();
    }

    // SAFETY: A null buffer asks libproc for the number of PID slots to allocate.
    let capacity = unsafe { libc::proc_listpgrppids(pgid, std::ptr::null_mut(), 0) };
    let Some(bytes) = capacity
        .checked_mul(size_of::<libc::pid_t>() as libc::c_int)
        .filter(|&bytes| bytes > 0)
    else {
        return Vec::new();
    };
    let mut pids = vec![0; capacity as usize];
    // SAFETY: The buffer has `bytes` writable bytes, aligned for pid_t.
    let count = unsafe { libc::proc_listpgrppids(pgid, pids.as_mut_ptr().cast(), bytes) };
    pids.truncate(count.max(0) as usize);
    pids.into_iter()
        .filter(|&pid| pid > 0)
        .map(|pid| pid as u32)
        .collect()
}

#[cfg(not(target_os = "macos"))]
pub fn group_members(_pgid: u32) -> Vec<u32> {
    Vec::new()
}

#[cfg(target_os = "macos")]
pub fn sample_group(pgid: u32) -> Option<Sample> {
    let members: Vec<_> = group_members(pgid)
        .into_iter()
        .filter_map(read_member)
        .collect();
    (!members.is_empty()).then_some(Sample {
        leader: pgid,
        members,
    })
}

#[cfg(not(target_os = "macos"))]
pub fn sample_group(_pgid: u32) -> Option<Sample> {
    None
}

#[cfg(target_os = "macos")]
fn read_member(pid: u32) -> Option<Member> {
    let mut task = std::mem::MaybeUninit::<libc::proc_taskinfo>::uninit();
    let task_size = size_of::<libc::proc_taskinfo>() as libc::c_int;
    // SAFETY: The buffer and its size match PROC_PIDTASKINFO.
    let copied = unsafe {
        libc::proc_pidinfo(
            pid as libc::pid_t,
            libc::PROC_PIDTASKINFO,
            0,
            task.as_mut_ptr().cast(),
            task_size,
        )
    };
    if copied != task_size {
        return None;
    }
    // SAFETY: A full record was returned.
    let resident_bytes = unsafe { task.assume_init() }.pti_resident_size;

    let mut usage = std::mem::MaybeUninit::<libc::rusage_info_v2>::uninit();
    // SAFETY: RUSAGE_INFO_V2 writes a rusage_info_v2 record on success.
    let result = unsafe {
        libc::proc_pid_rusage(
            pid as libc::pid_t,
            libc::RUSAGE_INFO_V2,
            usage.as_mut_ptr().cast(),
        )
    };
    let footprint_bytes = if result == 0 {
        // SAFETY: libproc initialized the record.
        unsafe { usage.assume_init() }.ri_phys_footprint
    } else {
        0
    };
    Some(Member {
        pid,
        resident_bytes,
        footprint_bytes,
    })
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use std::{
        fs::File,
        io::{BufRead, BufReader},
    };
    use tempest_process::{PipedChild, SpawnStdin, Spec, spawn_clean};

    fn shell(script: &str) -> PipedChild {
        spawn_clean(
            &Spec {
                program: "/bin/sh".into(),
                args: vec!["-c".into(), script.into()],
                cwd: std::env::temp_dir(),
                env: Vec::new(),
                env_remove: Vec::new(),
            },
            SpawnStdin::Piped,
        )
        .unwrap()
    }

    #[test]
    fn a_process_group_lists_its_leader_and_children_with_resident_sizes() {
        let leader = shell(
            r#"/bin/sleep 30 & child=$!; printf '%s\n' "$child"; read -r stop; kill "$child"; wait "$child""#,
        );
        let pgid = leader.pid.id();
        let mut line = String::new();
        BufReader::new(File::from(leader.stdout))
            .read_line(&mut line)
            .unwrap();
        let child = line.trim().parse::<u32>().unwrap();
        let pids = group_members(pgid);
        let sample = sample_group(pgid).expect("a running group");
        drop(leader.stdin);
        leader.pid.wait().unwrap();
        assert!(pids.contains(&pgid) && pids.contains(&child), "{pids:?}");
        assert_eq!(sample.leader, pgid);
        for pid in [pgid, child] {
            assert!(
                sample
                    .members
                    .iter()
                    .any(|m| m.pid == pid && m.resident_bytes > 0),
                "{sample:?}"
            );
        }
        assert!(sample.total() > 0);
    }

    #[test]
    fn an_exited_group_samples_as_nothing() {
        let process = shell("exit 0");
        let pgid = process.pid.id();
        assert!(process.pid.wait().unwrap().success());
        assert!(group_members(pgid).is_empty());
        assert_eq!(sample_group(pgid), None);
    }

    #[test]
    fn a_member_reports_resident_and_footprint_sizes() {
        let process = shell("printf 'ready\\n'; read -r stop");
        let mut line = String::new();
        BufReader::new(File::from(process.stdout))
            .read_line(&mut line)
            .unwrap();
        assert_eq!(line.trim(), "ready");
        let sample = sample_group(process.pid.id()).expect("a running group");
        drop(process.stdin);
        process.pid.wait().unwrap();
        let member = sample
            .members
            .iter()
            .find(|m| m.pid == sample.leader)
            .unwrap();
        assert!(
            member.resident_bytes > 0 && member.footprint_bytes > 0,
            "{member:?}"
        );
    }
}

#[cfg(test)]
mod sample_tests {
    use super::*;

    #[test]
    fn largest_child_uses_footprint_and_excludes_the_leader() {
        let sample = Sample {
            leader: 10,
            members: vec![
                Member {
                    pid: 10,
                    resident_bytes: 100,
                    footprint_bytes: 100,
                },
                Member {
                    pid: 11,
                    resident_bytes: 30,
                    footprint_bytes: 70,
                },
                Member {
                    pid: 12,
                    resident_bytes: 50,
                    footprint_bytes: 40,
                },
            ],
        };
        assert_eq!(sample.total(), 180);
        assert_eq!(sample.largest_child(), 70);
    }
}

use crate::lifecycle::{Event, ServerId};
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{sync::mpsc, task::JoinHandle};

pub(crate) struct Watch(JoinHandle<()>);

impl Watch {
    pub(crate) async fn stop(mut self) {
        self.0.abort();
        let _ = (&mut self.0).await;
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub(crate) fn watch(
    pgid: u32,
    server: ServerId,
    events: mpsc::UnboundedSender<Event>,
    peak_child: Arc<AtomicU64>,
) -> Option<Watch> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    Some(Watch(tokio::spawn(async move {
        loop {
            if let Some(sample) = sample_group(pgid) {
                peak_child.fetch_max(sample.largest_child(), Ordering::Relaxed);
                if events.send(Event::Memory { server, sample }).is_err() {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    })))
}

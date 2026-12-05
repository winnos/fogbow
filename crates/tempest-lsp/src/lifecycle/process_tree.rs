//! macOS language-server tools that lead their own process groups.

use std::{collections::HashMap, mem::MaybeUninit};

#[derive(Default)]
pub(super) struct Groups(HashMap<u32, (u64, u64)>);

impl Groups {
    pub(super) fn extend_from(&mut self, server: u32) {
        let mut pending = vec![server];
        while let Some(parent) = pending.pop() {
            for pid in children(parent) {
                let Some(info) = process(pid).filter(|info| info.pbi_ppid == parent) else {
                    continue;
                };
                if pid == info.pbi_pgid {
                    self.0.insert(pid, started(&info));
                }
                pending.push(pid);
            }
        }
    }

    pub(super) fn kill(self) -> Vec<u32> {
        self.0
            .into_iter()
            .filter_map(|(pid, start)| {
                // Across a graceful shutdown attempt a group leader might have
                // exited. Signal only the group whose leader we observed.
                let info = process(pid)?;
                if info.pbi_pgid == pid && started(&info) == start {
                    // SAFETY: This positive group ID belongs to the observed descendant.
                    if unsafe { libc::killpg(pid as libc::pid_t, libc::SIGKILL) } == 0 {
                        return Some(pid);
                    }
                }
                None
            })
            .collect()
    }
}

fn children(parent: u32) -> Vec<u32> {
    let mut pids = vec![0u32; 16];
    loop {
        let bytes = (pids.len() * size_of::<u32>()) as libc::c_int;
        // SAFETY: The buffer has `bytes` writable bytes aligned for a PID record.
        let count = unsafe {
            libc::proc_listchildpids(parent as libc::pid_t, pids.as_mut_ptr().cast(), bytes)
        }
        .max(0) as usize;
        if count < pids.len() {
            pids.truncate(count);
            pids.retain(|pid| *pid > 1);
            return pids;
        }
        pids.resize(pids.len() * 2, 0);
    }
}

fn process(pid: u32) -> Option<libc::proc_bsdinfo> {
    let mut info = MaybeUninit::<libc::proc_bsdinfo>::uninit();
    let bytes = size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: The buffer and its size match PROC_PIDTBSDINFO.
    let copied = unsafe {
        libc::proc_pidinfo(
            pid as libc::pid_t,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            bytes,
        )
    };
    // SAFETY: libproc initialized the full record when the size matches.
    (copied == bytes).then(|| unsafe { info.assume_init() })
}

fn started(info: &libc::proc_bsdinfo) -> (u64, u64) {
    (info.pbi_start_tvsec, info.pbi_start_tvusec)
}

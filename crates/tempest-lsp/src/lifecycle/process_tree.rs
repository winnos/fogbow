//! macOS language-server tools that lead their own process groups.

use std::{collections::HashMap, mem::MaybeUninit};

#[derive(Default)]
pub(super) struct Groups {
    server_identity: Option<u64>,
    leaders: HashMap<u32, (u64, u64)>,
}

impl Groups {
    pub(super) fn extend_from(&mut self, server: u32) {
        if self.server_identity.is_none() {
            self.server_identity = process_with_identity(server)
                .map(|process| process.unique_id)
                .filter(|id| *id != 0);
        }
        let mut pending = vec![server];
        while let Some(parent) = pending.pop() {
            for pid in children(parent) {
                let Some(info) = process(pid).filter(|info| info.pbi_ppid == parent) else {
                    continue;
                };
                if pid == info.pbi_pgid {
                    self.leaders.insert(pid, started(&info));
                }
                pending.push(pid);
            }
        }
    }

    pub(super) fn kill_recorded(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.leaders)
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

    pub(super) fn kill_orphaned(&mut self) -> Vec<u32> {
        let Some(server) = self.server_identity.take() else {
            return Vec::new();
        };
        // SAFETY: list_pids supplies an appropriately sized and aligned buffer.
        for pid in list_pids(|pids, bytes| unsafe {
            libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes)
        }) {
            if let Some(process) = process_with_identity(pid)
                && process.original_parent_id == server
                && process.bsd.pbi_pgid == pid
            {
                self.leaders.insert(pid, started(&process.bsd));
            }
        }
        self.kill_recorded()
    }
}

fn children(parent: u32) -> Vec<u32> {
    // SAFETY: list_pids supplies an appropriately sized and aligned buffer.
    list_pids(|pids, bytes| unsafe {
        libc::proc_listchildpids(parent as libc::pid_t, pids.as_mut_ptr().cast(), bytes)
    })
}

fn list_pids(mut read: impl FnMut(&mut [u32], libc::c_int) -> libc::c_int) -> Vec<u32> {
    let mut pids = vec![0u32; 16];
    loop {
        let bytes = (pids.len() * size_of::<u32>()) as libc::c_int;
        let count = read(&mut pids, bytes).max(0) as usize;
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

// The kernel retains the original parent's unique ID even after reparenting.
// A system that does not expose this libproc flavor still uses the snapshots.
#[repr(C)]
struct ProcessIdentity {
    bsd: libc::proc_bsdinfo,
    _uuid: [u8; 16],
    unique_id: u64,
    original_parent_id: u64,
    _reserved: [u64; 3],
}

fn process_with_identity(pid: u32) -> Option<ProcessIdentity> {
    const PROC_PIDT_BSDINFOWITHUNIQID: libc::c_int = 18;
    let mut info = MaybeUninit::<ProcessIdentity>::uninit();
    let bytes = size_of::<ProcessIdentity>() as libc::c_int;
    // SAFETY: The buffer matches the BSD info plus unique identifier layout.
    let copied = unsafe {
        libc::proc_pidinfo(
            pid as libc::pid_t,
            PROC_PIDT_BSDINFOWITHUNIQID,
            0,
            info.as_mut_ptr().cast(),
            bytes,
        )
    };
    (copied == bytes).then(|| unsafe { info.assume_init() })
}

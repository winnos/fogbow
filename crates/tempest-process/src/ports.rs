//! Listening TCP sockets in process trees owned by this process.

use std::net::IpAddr;

pub const MAX_PIDS: usize = 1024;
pub const MAX_LISTENERS: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listener {
    pub pid: u32,
    pub port: u16,
    pub address: IpAddr,
    pub name: String,
}

#[cfg(target_os = "macos")]
pub use macos::{listeners, tree};

#[cfg(not(target_os = "macos"))]
pub fn tree(_roots: &[u32]) -> Vec<u32> {
    Vec::new()
}

#[cfg(not(target_os = "macos"))]
pub fn listeners(_pids: &[u32]) -> Vec<Listener> {
    Vec::new()
}

pub fn scan(roots: &[u32]) -> Vec<Listener> {
    listeners(&tree(roots))
}

#[cfg(target_os = "macos")]
mod macos {
    use std::{
        collections::HashSet,
        mem::{MaybeUninit, offset_of},
        net::{IpAddr, Ipv4Addr, Ipv6Addr},
    };

    use super::{Listener, MAX_LISTENERS, MAX_PIDS};

    const PROC_PIDFDSOCKETINFO: libc::c_int = 3;
    const SOCKINFO_TCP: i32 = 2;
    const TSI_S_LISTEN: i32 = 1;

    // The integer and address fields used here, with the intervening bytes
    // reserved, mirror <sys/proc_info.h> on the macOS 64-bit ABI.
    #[repr(C)]
    struct TcpSockInfo {
        _foreign_port: i32,
        local_port: i32,
        _before_local_addr: [u8; 40],
        local_addr: [u8; 16],
        _before_state: [u8; 16],
        state: i32,
        _after_state: [u8; 36],
    }

    #[repr(C)]
    struct SocketInfo {
        _before_family: [u8; 160],
        family: i32,
        _before_kind: [u8; 68],
        kind: i32,
        _reserved: u32,
        tcp: TcpSockInfo,
        _rest_of_union: [u8; 408],
    }

    #[repr(C, align(8))]
    struct SocketFdInfo {
        _file_info: [u8; 24],
        socket: SocketInfo,
    }

    const _: () = {
        assert!(size_of::<SocketFdInfo>() == 792);
        assert!(size_of::<SocketInfo>() == 768);
        assert!(offset_of!(SocketFdInfo, socket) == 24);
        assert!(offset_of!(SocketInfo, family) == 160);
        assert!(offset_of!(SocketInfo, kind) == 232);
        assert!(offset_of!(SocketInfo, tcp) == 240);
        assert!(offset_of!(TcpSockInfo, local_port) == 4);
        assert!(offset_of!(TcpSockInfo, local_addr) == 48);
        assert!(offset_of!(TcpSockInfo, state) == 80);
    };

    pub fn tree(roots: &[u32]) -> Vec<u32> {
        let own_pid = std::process::id();
        let mut seen = HashSet::new();
        let mut pids = Vec::new();
        let mut buffer = [0; MAX_PIDS];
        let bytes = size_of_val(&buffer) as libc::c_int;
        for pid in roots.iter().copied() {
            if pids.len() == MAX_PIDS {
                break;
            }
            if pid == 0 || pid == own_pid || seen.contains(&pid) {
                continue;
            }
            let Some(info) = process_info(pid) else {
                continue;
            };
            if info.pbi_ppid != own_pid || info.pbi_status == libc::SZOMB {
                continue;
            }
            let mut next = pids.len();
            pids.push(pid);
            seen.insert(pid);
            if info.pbi_pgid == pid {
                // SAFETY: buffer has `bytes` writable bytes aligned for pid_t.
                let count = unsafe {
                    libc::proc_listpgrppids(pid as libc::pid_t, buffer.as_mut_ptr().cast(), bytes)
                };
                extend_pids(&mut pids, &mut seen, &buffer, count, own_pid);
            }
            while next < pids.len() && pids.len() < MAX_PIDS {
                // SAFETY: buffer has `bytes` writable bytes aligned for pid_t.
                let count = unsafe {
                    libc::proc_listchildpids(
                        pids[next] as libc::pid_t,
                        buffer.as_mut_ptr().cast(),
                        bytes,
                    )
                };
                extend_pids(&mut pids, &mut seen, &buffer, count, own_pid);
                next += 1;
            }
        }
        pids
    }

    fn process_info(pid: u32) -> Option<libc::proc_bsdinfo> {
        let pid = libc::pid_t::try_from(pid).ok()?;
        let mut info = MaybeUninit::<libc::proc_bsdinfo>::zeroed();
        let bytes = size_of::<libc::proc_bsdinfo>() as libc::c_int;
        // SAFETY: The writable buffer and its size match PROC_PIDTBSDINFO.
        let copied = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTBSDINFO,
                0,
                info.as_mut_ptr().cast(),
                bytes,
            )
        };
        // SAFETY: The full record was returned and it contains only integers.
        (copied == bytes).then(|| unsafe { info.assume_init() })
    }

    fn extend_pids(
        pids: &mut Vec<u32>,
        seen: &mut HashSet<u32>,
        buffer: &[libc::pid_t],
        count: libc::c_int,
        own_pid: u32,
    ) {
        for &pid in buffer.iter().take(count.max(0) as usize) {
            if pids.len() == MAX_PIDS {
                break;
            }
            if pid > 0 && pid as u32 != own_pid && seen.insert(pid as u32) {
                pids.push(pid as u32);
            }
        }
    }

    pub fn listeners(pids: &[u32]) -> Vec<Listener> {
        let mut listeners = Vec::new();
        let fd_size = size_of::<libc::proc_fdinfo>();
        let mut fds = Vec::<MaybeUninit<libc::proc_fdinfo>>::new();
        for pid in pids.iter().copied().take(MAX_PIDS) {
            let Ok(raw_pid) = libc::pid_t::try_from(pid) else {
                continue;
            };
            // SAFETY: A null buffer asks for the required size in bytes.
            let bytes = unsafe {
                libc::proc_pidinfo(raw_pid, libc::PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0)
            };
            if bytes <= 0 || !(bytes as usize).is_multiple_of(fd_size) {
                continue;
            }
            fds.resize_with(bytes as usize / fd_size, MaybeUninit::uninit);
            // SAFETY: fds has `bytes` writable bytes aligned for proc_fdinfo.
            let copied = unsafe {
                libc::proc_pidinfo(
                    raw_pid,
                    libc::PROC_PIDLISTFDS,
                    0,
                    fds.as_mut_ptr().cast(),
                    bytes,
                )
            };
            if copied <= 0 || copied > bytes || !(copied as usize).is_multiple_of(fd_size) {
                continue;
            }
            let mut name = None;
            for fd in &fds[..copied as usize / fd_size] {
                // SAFETY: Only the whole records returned by libproc are read.
                let fd = unsafe { fd.assume_init_ref() };
                if fd.proc_fdtype != libc::PROX_FDTYPE_SOCKET as u32 {
                    continue;
                }
                let Some((port, address)) = read_socket(raw_pid, fd.proc_fd) else {
                    continue;
                };
                if name.is_none() {
                    name = process_name(raw_pid);
                }
                let Some(name) = &name else {
                    break;
                };
                listeners.push(Listener {
                    pid,
                    port,
                    address,
                    name: name.clone(),
                });
                if listeners.len() == MAX_LISTENERS {
                    return listeners;
                }
            }
        }
        listeners
    }

    fn read_socket(pid: libc::pid_t, fd: libc::c_int) -> Option<(u16, IpAddr)> {
        let mut record = MaybeUninit::<SocketFdInfo>::zeroed();
        let bytes = size_of::<SocketFdInfo>() as libc::c_int;
        // SAFETY: The writable buffer is aligned and has the checked SDK size.
        let copied = unsafe {
            libc::proc_pidfdinfo(
                pid,
                fd,
                PROC_PIDFDSOCKETINFO,
                record.as_mut_ptr().cast(),
                bytes,
            )
        };
        if copied != bytes {
            return None;
        }
        // SAFETY: The full record was returned and the mirror has no invalid bit patterns.
        let socket = unsafe { record.assume_init() }.socket;
        if socket.kind != SOCKINFO_TCP || socket.tcp.state != TSI_S_LISTEN {
            return None;
        }
        let bytes = socket.tcp.local_addr;
        let address = match socket.family {
            libc::AF_INET => Ipv4Addr::new(bytes[12], bytes[13], bytes[14], bytes[15]).into(),
            libc::AF_INET6 => Ipv6Addr::from(bytes).into(),
            _ => return None,
        };
        let port = u16::from_be(socket.tcp.local_port as u16);
        (port != 0).then_some((port, address))
    }

    fn process_name(pid: libc::pid_t) -> Option<String> {
        let mut name = [0u8; 2 * libc::MAXCOMLEN];
        // SAFETY: name has name.len() writable bytes.
        let copied = unsafe { libc::proc_name(pid, name.as_mut_ptr().cast(), name.len() as u32) };
        if copied <= 0 {
            return None;
        }
        let end = name
            .iter()
            .position(|&byte| byte == 0)
            .unwrap_or(name.len());
        Some(String::from_utf8_lossy(&name[..end]).into_owned())
    }
}

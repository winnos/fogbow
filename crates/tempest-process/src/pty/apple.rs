use std::{
    collections::BTreeMap,
    env,
    ffi::{CString, OsStr, c_char},
    io, mem,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd, RawFd},
        unix::{ffi::OsStrExt, process::ExitStatusExt},
    },
    process::ExitStatus,
    ptr::{self, NonNull},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicI32, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use crate::{
    ProcessError, Spec,
    spawn::{
        apple::{c_string, invalid_input, pointers, validate},
        wait_pid,
    },
    unix::close_inherited_fds,
};

use super::{check, reset_signals, start_foreground_guard};

pub(super) struct Page {
    gate: AtomicBool,
    errno: AtomicI32,
    guard_pid: AtomicI32,
    guard_ready: AtomicBool,
}

struct Shared(NonNull<Page>);

impl Shared {
    const LEN: usize = mem::size_of::<Page>();

    fn new() -> io::Result<Self> {
        let address = unsafe {
            libc::mmap(
                ptr::null_mut(),
                Self::LEN,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED | libc::MAP_ANON,
                -1,
                0,
            )
        };
        if address == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        let page = NonNull::<Page>::new(address.cast()).expect("non-null mmap address");
        unsafe {
            page.write(Page {
                gate: AtomicBool::new(false),
                errno: AtomicI32::new(0),
                guard_pid: AtomicI32::new(0),
                guard_ready: AtomicBool::new(false),
            });
        }
        Ok(Self(page))
    }

    fn page(&self) -> &Page {
        unsafe { self.0.as_ref() }
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        unsafe { libc::munmap(self.0.as_ptr().cast(), Self::LEN) };
    }
}

struct Exec {
    _argv: Vec<CString>,
    _env: Vec<CString>,
    argv: Vec<*mut c_char>,
    envp: Vec<*mut c_char>,
    cwd: CString,
    candidates: Vec<Candidate>,
    search_path: bool,
}

enum Candidate {
    Path {
        path: CString,
        shell_argv: Vec<*mut c_char>,
    },
    Overlong(Vec<u8>),
}

impl Candidate {
    fn new(path: CString, argv: &[*mut c_char]) -> Self {
        let mut shell_argv = Vec::with_capacity(argv.len() + 1);
        shell_argv.extend([argv[0], path.as_ptr().cast_mut()]);
        shell_argv.extend_from_slice(&argv[1..]);
        Self::Path { path, shell_argv }
    }
}

impl Exec {
    fn new(spec: &Spec) -> io::Result<Self> {
        spec.assert_valid_env();
        let program = spec.program.as_os_str();
        let args = std::iter::once(program)
            .chain(spec.args.iter().map(AsRef::as_ref))
            .map(c_string)
            .collect::<io::Result<Vec<_>>>()?;
        let cwd = c_string(spec.cwd.as_os_str())?;
        let argv = pointers(&args);
        let mut env = env::vars_os().collect::<BTreeMap<_, _>>();
        for (key, value) in &spec.env {
            validate(key.as_bytes())?;
            validate(value.as_bytes())?;
            env.insert(key.clone(), value.clone());
        }
        for key in &spec.env_remove {
            validate(key.as_bytes())?;
            env.remove(key);
        }
        let search_path = !program.is_empty() && !program.as_bytes().contains(&b'/');
        let candidates = if search_path {
            let path = env
                .get(OsStr::new("PATH"))
                .map_or(OsStr::new("/usr/bin:/bin"), AsRef::as_ref);
            env::split_paths(path)
                .map(|entry| {
                    let entry = entry.as_os_str().as_bytes();
                    let entry = if entry.is_empty() { b"." } else { entry };
                    if entry.len() + program.len() + 2 > libc::MAXPATHLEN as usize {
                        return Ok(Candidate::Overlong(entry.to_vec()));
                    }
                    let mut candidate = entry.to_vec();
                    candidate.push(b'/');
                    candidate.extend_from_slice(program.as_bytes());
                    Ok(Candidate::new(
                        CString::new(candidate).map_err(invalid_input)?,
                        &argv,
                    ))
                })
                .collect::<io::Result<_>>()?
        } else {
            vec![Candidate::new(args[0].clone(), &argv)]
        };
        let env = env
            .iter()
            .map(|(key, value)| {
                let mut entry = key.as_bytes().to_vec();
                entry.push(b'=');
                entry.extend_from_slice(value.as_bytes());
                CString::new(entry).map_err(invalid_input)
            })
            .collect::<io::Result<Vec<_>>>()?;
        let envp = pointers(&env);
        Ok(Self {
            _argv: args,
            _env: env,
            argv,
            envp,
            cwd,
            candidates,
            search_path,
        })
    }

    // Reproduce Darwin's execvp search with prebuilt paths and argument arrays.
    fn run(&self) -> libc::c_int {
        let mut denied = false;
        let mut last_error = libc::ENOENT;
        for candidate in &self.candidates {
            let (path, shell_argv) = match candidate {
                Candidate::Path { path, shell_argv } => (path, shell_argv),
                Candidate::Overlong(entry) => {
                    for part in [b"execvP: ".as_slice(), entry, b": path too long\n"] {
                        unsafe {
                            libc::write(libc::STDERR_FILENO, part.as_ptr().cast(), part.len())
                        };
                    }
                    continue;
                }
            };
            unsafe {
                libc::execve(
                    path.as_ptr(),
                    self.argv.as_ptr().cast(),
                    self.envp.as_ptr().cast(),
                )
            };
            let errno = unsafe { *libc::__error() };
            last_error = errno;
            match errno {
                libc::ENOENT | libc::ENOTDIR | libc::ELOOP | libc::ENAMETOOLONG => {}
                libc::E2BIG | libc::ENOMEM | libc::ETXTBSY => return errno,
                libc::ENOEXEC => {
                    unsafe {
                        libc::execve(
                            c"/bin/sh".as_ptr(),
                            shell_argv.as_ptr().cast(),
                            self.envp.as_ptr().cast(),
                        )
                    };
                    return unsafe { *libc::__error() };
                }
                _ => {
                    // Darwin distinguishes an inaccessible directory from a
                    // candidate that exists but cannot be executed.
                    let mut stat = mem::MaybeUninit::uninit();
                    if unsafe { libc::stat(path.as_ptr(), stat.as_mut_ptr()) } == -1 {
                        last_error = unsafe { *libc::__error() };
                    } else if errno == libc::EACCES {
                        denied = true;
                    } else {
                        return errno;
                    }
                }
            }
        }
        if denied {
            libc::EACCES
        } else if self.search_path {
            libc::ENOENT
        } else {
            last_error
        }
    }
}

pub(super) struct Child {
    pid: libc::pid_t,
    pub(super) guard: libc::pid_t,
}

impl Child {
    pub(super) fn id(&self) -> u32 {
        self.pid as u32
    }

    pub(super) fn wait(&mut self) -> io::Result<ExitStatus> {
        let mut status = 0;
        wait_pid(self.pid, &mut status, 0)?;
        Ok(ExitStatus::from_raw(status))
    }
}

pub(super) fn start(
    spec: &Spec,
    slave: &OwnedFd,
    guard: RawFd,
    fd_limit: RawFd,
) -> Result<Child, ProcessError> {
    let slave_copy = if slave.as_raw_fd() <= libc::STDERR_FILENO {
        let fd = unsafe { libc::fcntl(slave.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 3) };
        check(fd).map_err(ProcessError::Io)?;
        Some(unsafe { OwnedFd::from_raw_fd(fd) })
    } else {
        None
    };
    let slave = slave_copy.as_ref().unwrap_or(slave).as_raw_fd();
    start_exec(spec, slave, guard, fd_limit).map_err(ProcessError::Spawn)
}

fn start_exec(spec: &Spec, slave: RawFd, guard: RawFd, fd_limit: RawFd) -> io::Result<Child> {
    let exec = Exec::new(spec)?;
    let queue = queue()?;
    let shared = Shared::new()?;
    let page = shared.page();
    let parent = unsafe { libc::getpid() };
    let pid = unsafe { libc::fork() };
    check(pid)?;
    if pid == 0 {
        child(&exec, parent, slave, guard, fd_limit, page);
    }
    let mut child = Child { pid, guard: 0 };
    let mut ready = [event(0, 0, 0, 0)];
    let result = change(
        queue.as_raw_fd(),
        &[watch_process(pid, libc::NOTE_EXEC | libc::NOTE_EXIT)],
    )
    .and_then(|()| {
        // A registration after exec would miss NOTE_EXEC.
        page.gate.store(true, Ordering::Release);
        wait_events(queue.as_raw_fd(), &mut ready).map(|_| ready[0].fflags)
    });
    let flags = match result {
        Ok(flags) => flags,
        Err(error) => {
            unsafe { libc::kill(pid, libc::SIGKILL) };
            let _ = child.wait();
            return Err(error);
        }
    };
    if flags & libc::NOTE_EXEC == 0 {
        let errno = page.errno.load(Ordering::Acquire);
        if errno != 0 {
            let _ = child.wait();
            return Err(io::Error::from_raw_os_error(errno));
        }
        // A signal before exec leaves no errno. The session reports it on wait.
    }
    child.guard = page.guard_pid.load(Ordering::Acquire);
    Ok(child)
}

fn child(
    exec: &Exec,
    parent: libc::pid_t,
    slave: RawFd,
    guard: RawFd,
    fd_limit: RawFd,
    page: &Page,
) -> ! {
    // All storage used below was prepared before fork or lives on the stack.
    while !page.gate.load(Ordering::Acquire) {
        if unsafe { libc::getppid() } != parent {
            unsafe { libc::_exit(127) };
        }
        pause();
    }
    let setup = || unsafe {
        for fd in [libc::STDIN_FILENO, libc::STDOUT_FILENO, libc::STDERR_FILENO] {
            check(libc::dup2(slave, fd))?;
        }
        check(libc::chdir(exec.cwd.as_ptr()))?;
        let mut pipe: libc::sigaction = mem::zeroed();
        pipe.sa_sigaction = libc::SIG_DFL;
        check(libc::sigemptyset(&mut pipe.sa_mask))?;
        check(libc::sigaction(libc::SIGPIPE, &pipe, ptr::null_mut()))?;
        reset_signals()?;
        check(libc::setsid())?;
        check(libc::ioctl(libc::STDIN_FILENO, libc::TIOCSCTTY as _, 0))?;
        close_inherited_fds(fd_limit);
        start_foreground_guard(guard, fd_limit, parent, page)
    };
    let errno = match setup() {
        Ok(()) => exec.run(),
        Err(error) => error.raw_os_error().unwrap_or(libc::EINVAL),
    };
    page.errno.store(errno, Ordering::Release);
    unsafe { libc::_exit(127) };
}

fn pause() {
    let delay = libc::timespec {
        tv_sec: 0,
        tv_nsec: 20_000,
    };
    unsafe { libc::nanosleep(&delay, ptr::null_mut()) };
}

pub(super) fn await_guard(guard: libc::pid_t, page: &Page) -> ! {
    while !page.guard_ready.load(Ordering::Acquire) {
        if !matches!(wait_pid(guard, &mut 0, libc::WNOHANG), Ok(0)) {
            unsafe { libc::_exit(1) };
        }
        pause();
    }
    page.guard_pid.store(guard, Ordering::Release);
    unsafe { libc::_exit(0) };
}

pub(super) fn guard_wait(
    socket: RawFd,
    fd_limit: RawFd,
    parent: libc::pid_t,
    page: &Page,
) -> Option<libc::pid_t> {
    let queue = queue().unwrap_or_else(|_| unsafe { libc::_exit(1) });
    let fd = queue.as_raw_fd();
    let read = event(socket as _, libc::EVFILT_READ, libc::EV_ADD, 0);
    if let Err(error) = change(fd, &[read, watch_process(parent, libc::NOTE_EXIT)]) {
        unsafe { libc::_exit(i32::from(error.raw_os_error() != Some(libc::ESRCH))) };
    }
    page.guard_ready.store(true, Ordering::Release);
    for inherited in 0..fd_limit {
        if inherited != socket && inherited != fd {
            unsafe { libc::close(inherited) };
        }
    }
    let mut ready = [event(0, 0, 0, 0); 2];
    let mut bytes = [0; mem::size_of::<libc::pid_t>()];
    let mut received = 0;
    loop {
        let count = wait_events(fd, &mut ready).unwrap_or_else(|_| unsafe { libc::_exit(1) });
        let parent_exited = ready[..count]
            .iter()
            .any(|event| event.filter == libc::EVFILT_PROC && event.fflags & libc::NOTE_EXIT != 0);
        // A pending message takes priority over host exit. Zero tells the guard
        // to leave even when a foreign process is holding a copy of the socket.
        loop {
            let unread = &mut bytes[received..];
            let count = unsafe {
                libc::recv(
                    socket,
                    unread.as_mut_ptr().cast(),
                    unread.len(),
                    libc::MSG_DONTWAIT,
                )
            };
            match count {
                0 => return None,
                1.. => {
                    received += count as usize;
                    if received == bytes.len() {
                        return Some(libc::pid_t::from_ne_bytes(bytes));
                    }
                }
                _ => match unsafe { *libc::__error() } {
                    libc::EINTR => continue,
                    libc::EAGAIN if parent_exited => return None,
                    libc::EAGAIN => break,
                    _ => unsafe { libc::_exit(1) },
                },
            }
        }
    }
}

pub(super) struct Trigger(Arc<OwnedFd>);

const WAKE_EVENT: libc::uintptr_t = 1;

pub(super) fn wake_channel() -> io::Result<(Trigger, Arc<OwnedFd>)> {
    let queue = Arc::new(queue()?);
    change(
        queue.as_raw_fd(),
        &[event(WAKE_EVENT, libc::EVFILT_USER, libc::EV_ADD, 0)],
    )?;
    Ok((Trigger(Arc::clone(&queue)), queue))
}

impl Drop for Trigger {
    fn drop(&mut self) {
        // The pollers leave the event queued so readiness stays level-triggered.
        let trigger = event(WAKE_EVENT, libc::EVFILT_USER, 0, libc::NOTE_TRIGGER);
        let _ = change(self.0.as_raw_fd(), &[trigger]);
    }
}

pub(super) enum GuardExit {
    Watching(OwnedFd),
    Exited,
    Unavailable,
}

impl GuardExit {
    pub(super) fn watch(pid: libc::pid_t) -> Self {
        let result = queue().and_then(|queue| {
            change(queue.as_raw_fd(), &[watch_process(pid, libc::NOTE_EXIT)])?;
            Ok(queue)
        });
        match result {
            Ok(queue) => Self::Watching(queue),
            Err(error) if error.raw_os_error() == Some(libc::ESRCH) => Self::Exited,
            Err(_) => Self::Unavailable,
        }
    }

    pub(super) fn wait(self, timeout: Duration) {
        let queue = match self {
            Self::Watching(queue) => queue,
            Self::Exited => return,
            Self::Unavailable => {
                // Preserve the bounded grace if process observation failed.
                thread::sleep(timeout);
                return;
            }
        };
        let until = Instant::now() + timeout;
        let mut ready = event(0, 0, 0, 0);
        loop {
            let remaining = until.saturating_duration_since(Instant::now());
            let timeout = libc::timespec {
                tv_sec: remaining.as_secs() as _,
                tv_nsec: remaining.subsec_nanos() as _,
            };
            let result =
                unsafe { libc::kevent(queue.as_raw_fd(), ptr::null(), 0, &mut ready, 1, &timeout) };
            if result >= 0 {
                return;
            }
            if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                thread::sleep(until.saturating_duration_since(Instant::now()));
                return;
            }
            if Instant::now() >= until {
                return;
            }
        }
    }
}

fn queue() -> io::Result<OwnedFd> {
    let fd = unsafe { libc::kqueue() };
    check(fd)?;
    // Darwin kqueues are close-on-exec and are not inherited by fork.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn event(ident: libc::uintptr_t, filter: i16, flags: u16, fflags: u32) -> libc::kevent {
    libc::kevent {
        ident,
        filter,
        flags,
        fflags,
        data: 0,
        udata: ptr::null_mut(),
    }
}

fn watch_process(pid: libc::pid_t, notes: u32) -> libc::kevent {
    event(pid as _, libc::EVFILT_PROC, libc::EV_ADD, notes)
}

fn change(queue: RawFd, changes: &[libc::kevent]) -> io::Result<()> {
    loop {
        let result = unsafe {
            libc::kevent(
                queue,
                changes.as_ptr(),
                changes.len() as _,
                ptr::null_mut(),
                0,
                ptr::null(),
            )
        };
        match check(result) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => return result,
        }
    }
}

fn wait_events(queue: RawFd, events: &mut [libc::kevent]) -> io::Result<usize> {
    loop {
        let count = unsafe {
            libc::kevent(
                queue,
                ptr::null(),
                0,
                events.as_mut_ptr(),
                events.len() as _,
                ptr::null(),
            )
        };
        match check(count) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => return result.map(|()| count as usize),
        }
    }
}

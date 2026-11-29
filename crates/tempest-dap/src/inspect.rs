use std::ffi::{OsStr, OsString};
use std::net::Ipv6Addr;
use std::path::{Path, PathBuf};
use sysinfo::{Pid, Process, ProcessRefreshKind, ProcessesToUpdate, System, Uid, UpdateKind};

const DEFAULT_HOST: &str = "127.0.0.1";
const DEFAULT_PORT: u16 = 9229;

pub struct ProcessFacts {
    pub pid: u32,
    pub executable: OsString,
    pub argv: Vec<OsString>,
    pub node_options: Option<OsString>,
    pub cwd: Option<PathBuf>,
    pub same_user: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InspectorPort {
    Fixed(u16),
    Random,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inspector {
    pub host: String,
    pub port: InspectorPort,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InspectorProcess {
    pub pid: u32,
    pub argv: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub inspector: Inspector,
}

impl InspectorProcess {
    /// Index of the script in argv, if Node was invoked with a script file.
    pub fn script_arg_index(&self) -> Option<usize> {
        apply_flags(
            self.argv.iter().skip(1),
            &mut false,
            &mut (None, DEFAULT_PORT),
        )
        .flatten()
        .map(|index| index + 1)
    }
}

/// Read Node inspector flags from `NODE_OPTIONS` and argv, including argv[0].
pub fn inspector(argv: &[OsString], node_options: Option<&OsStr>) -> Option<Inspector> {
    let mut active = false;
    let mut address = (None, DEFAULT_PORT);
    if let Some(node_options) = node_options {
        apply_flags(
            node_options.to_string_lossy().split_whitespace(),
            &mut active,
            &mut address,
        )?;
    }
    apply_flags(
        argv.iter().skip(1).map(|arg| arg.to_string_lossy()),
        &mut active,
        &mut address,
    )?;
    if !active {
        return None;
    }

    let (host, port) = address;
    let host = host.unwrap_or_else(|| DEFAULT_HOST.into());
    let port = if port == 0 {
        InspectorPort::Random
    } else {
        InspectorPort::Fixed(port)
    };
    Some(Inspector { host, port })
}

fn apply_flags(
    options: impl Iterator<Item = impl AsRef<str>>,
    active: &mut bool,
    address: &mut (Option<String>, u16),
) -> Option<Option<usize>> {
    let mut options = options.enumerate();
    let mut inline_script = false;
    while let Some((index, option)) = options.next() {
        let option = option.as_ref();
        if option == "--" {
            return Some(options.next().and_then(|(index, argument)| {
                (!inline_script && argument.as_ref() != "-").then_some(index)
            }));
        }
        if option == "-" {
            return Some(None);
        }
        if !option.starts_with('-') {
            return Some((!inline_script).then_some(index));
        }
        let (flag, value) = option
            .split_once('=')
            .map_or((option, None), |(flag, value)| (flag, Some(value)));
        match flag {
            "--inspect" | "--inspect-brk" | "--inspect-wait" => {
                *active = true;
                if let Some(value) = value {
                    apply_address(address, value)?;
                }
            }
            "--no-inspect" => *active = false,
            "--inspect-port" | "--debug-port" => match value {
                Some(value) => apply_address(address, value)?,
                None => apply_address(address, options.next()?.1.as_ref())?,
            },
            "-e" | "-p" | "--eval" | "--print" => {
                inline_script = true;
                if value.is_none() {
                    options.next();
                }
            }
            "-r"
            | "--require"
            | "--import"
            | "--loader"
            | "--env-file"
            | "--experimental-loader"
            | "-C"
            | "--conditions"
            | "--input-type"
            | "--title"
            | "--watch-path"
            | "--disable-warning"
                if value.is_none() =>
            {
                options.next();
            }
            _ => {}
        }
    }
    Some(None)
}

fn apply_address(address: &mut (Option<String>, u16), value: &str) -> Option<()> {
    let (host, port) = parse_address(value)?;
    if !host.is_empty() {
        address.0 = Some(normalise_host(host));
    }
    address.1 = port;
    Some(())
}

/// Convert wildcard bind addresses to loopback and strip IPv6 brackets.
pub fn normalise_host(host: &str) -> String {
    let host = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(host);
    match host {
        "0.0.0.0" => DEFAULT_HOST,
        "::" => "::1",
        host => host,
    }
    .to_owned()
}

/// Parse a typed attach address with a nonzero port.
pub fn parse_target(query: &str) -> Option<(String, u16)> {
    let (host, port) = parse_address(query.trim())?;
    if port == 0 {
        return None;
    }
    let host = if host.is_empty() || host.eq_ignore_ascii_case("localhost") {
        DEFAULT_HOST
    } else {
        host
    };
    Some((normalise_host(host), port))
}

fn parse_address(address: &str) -> Option<(&str, u16)> {
    let (host, port) = if let Some(address) = address.strip_prefix('[') {
        let (host, port) = address.split_once("]:")?;
        host.parse::<Ipv6Addr>().ok()?;
        (host, port)
    } else {
        let (host, port) = address.split_once(':').unwrap_or(("", address));
        if !host
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
        {
            return None;
        }
        (host, port)
    };
    if !port.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some((host, port.parse().ok()?))
}

pub fn candidates(facts: impl IntoIterator<Item = ProcessFacts>) -> Vec<InspectorProcess> {
    facts
        .into_iter()
        .filter(|process| {
            process.same_user
                && is_node(&process.executable)
                && !process
                    .argv
                    .iter()
                    .any(|arg| arg.as_encoded_bytes().ends_with(b"src/dapDebugServer.js"))
        })
        .filter_map(|process| {
            let inspector = inspector(&process.argv, process.node_options.as_deref())?;
            Some(InspectorProcess {
                pid: process.pid,
                argv: process
                    .argv
                    .into_iter()
                    .map(|arg| {
                        arg.into_string()
                            .unwrap_or_else(|arg| arg.to_string_lossy().into_owned())
                    })
                    .collect(),
                cwd: process.cwd,
                inspector,
            })
        })
        .collect()
}

fn is_node(executable: &OsStr) -> bool {
    Path::new(executable).file_name() == Some(OsStr::new("node"))
}

/// Snapshot local process facts and read extra details only for the current user's Node processes.
pub fn process_facts() -> Vec<ProcessFacts> {
    let Ok(current_pid) = sysinfo::get_current_pid() else {
        return Vec::new();
    };
    let mut system = System::new();
    refresh_identity(&mut system, ProcessesToUpdate::All);
    let Some(user) = system
        .process(current_pid)
        .and_then(Process::user_id)
        .cloned()
    else {
        return Vec::new();
    };
    let node_pids: Vec<_> = system
        .processes()
        .values()
        .filter(|process| {
            process.pid() != current_pid
                && process.user_id() == Some(&user)
                && process.exe().is_some_and(|exe| is_node(exe.as_os_str()))
        })
        .map(Process::pid)
        .collect();
    refresh_details(&mut system, &node_pids);
    system
        .processes()
        .values()
        .filter(|process| process.pid() != current_pid)
        .filter_map(|process| read_facts(process, &user))
        .collect()
}

pub fn scan() -> Vec<InspectorProcess> {
    candidates(process_facts())
}

fn refresh_identity(system: &mut System, processes: ProcessesToUpdate<'_>) {
    system.refresh_processes_specifics(
        processes,
        ProcessRefreshKind::new()
            .with_cmd(UpdateKind::OnlyIfNotSet)
            .with_exe(UpdateKind::OnlyIfNotSet)
            .with_user(UpdateKind::OnlyIfNotSet),
    );
}

fn refresh_details(system: &mut System, pids: &[Pid]) {
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(pids),
        ProcessRefreshKind::new()
            .with_environ(UpdateKind::OnlyIfNotSet)
            .with_cwd(UpdateKind::OnlyIfNotSet),
    );
}

fn read_facts(process: &Process, user: &Uid) -> Option<ProcessFacts> {
    let node_options = process.environ().iter().find_map(|entry| {
        let value = entry.as_encoded_bytes().strip_prefix(b"NODE_OPTIONS=")?;
        Some(String::from_utf8_lossy(value).into_owned().into())
    });
    Some(ProcessFacts {
        pid: process.pid().as_u32(),
        executable: process.exe()?.as_os_str().to_owned(),
        argv: process.cmd().to_vec(),
        node_options,
        cwd: process.cwd().map(Path::to_path_buf),
        same_user: process.user_id() == Some(user),
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::io::Read;
    use std::process::{Child, Command, Stdio};

    #[test]
    fn process_facts_read_argv_environment_and_cwd_of_a_spawned_child() {
        const CHILD_ENV: &str = "TEMPEST_INSPECT_TEST_CHILD";
        const TEST_NAME: &str =
            "inspect::tests::process_facts_read_argv_environment_and_cwd_of_a_spawned_child";
        if std::env::var_os(CHILD_ENV).is_some() {
            assert_eq!(std::io::stdin().read(&mut [0]).unwrap(), 0);
            return;
        }

        struct TestChild(Child);

        impl Drop for TestChild {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }

        let cwd = tempfile::tempdir().unwrap();
        let executable = std::env::current_exe().unwrap();
        let child = TestChild(
            Command::new(&executable)
                .args(["--exact", TEST_NAME])
                .env_clear()
                .env("NODE_OPTIONS", "--inspect=9555")
                .env(CHILD_ENV, "1")
                .current_dir(cwd.path())
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let mut system = System::new();
        let pid = sysinfo::Pid::from_u32(child.0.id());
        let current_pid = sysinfo::get_current_pid().unwrap();
        refresh_identity(&mut system, ProcessesToUpdate::Some(&[pid, current_pid]));
        refresh_details(&mut system, &[pid]);

        let current_user = system.process(current_pid).unwrap().user_id().unwrap();
        let facts = read_facts(system.process(pid).unwrap(), current_user).unwrap();
        assert_eq!(facts.pid, child.0.id());
        assert_eq!(
            Path::new(&facts.executable).file_name(),
            executable.file_name(),
        );
        assert_eq!(
            facts.argv,
            [
                executable.into_os_string(),
                "--exact".into(),
                TEST_NAME.into()
            ]
        );
        assert_eq!(
            facts.node_options.as_deref(),
            Some(OsStr::new("--inspect=9555"))
        );
        assert_eq!(facts.cwd, Some(cwd.path().canonicalize().unwrap()));
        assert!(facts.same_user);
    }
}

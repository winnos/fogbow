use std::ffi::{OsStr, OsString};
use std::fs::{self, Permissions};
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use sysinfo::{
    Pid, Process, ProcessRefreshKind, ProcessStatus, ProcessesToUpdate, Signal, System, UpdateKind,
};
use tempfile::TempDir;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrowserKind {
    Chrome,
    Edge,
}

impl BrowserKind {
    pub fn adapter_id(self) -> &'static str {
        match self {
            Self::Chrome => "pwa-chrome",
            Self::Edge => "pwa-msedge",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Chrome => "Google Chrome",
            Self::Edge => "Microsoft Edge",
        }
    }

    pub(crate) fn alternative(self) -> Self {
        match self {
            Self::Chrome => Self::Edge,
            Self::Edge => Self::Chrome,
        }
    }
}

pub fn candidates(kind: BrowserKind, home: &Path) -> Vec<PathBuf> {
    let names: &[&str] = match kind {
        BrowserKind::Chrome => &["Google Chrome", "Google Chrome Canary", "Chromium"],
        BrowserKind::Edge => &[
            "Microsoft Edge",
            "Microsoft Edge Beta",
            "Microsoft Edge Dev",
            "Microsoft Edge Canary",
        ],
    };
    [PathBuf::from("/Applications"), home.join("Applications")]
        .into_iter()
        .flat_map(|root| {
            names
                .iter()
                .map(move |name| root.join(format!("{name}.app/Contents/MacOS/{name}")))
        })
        .collect()
}

pub fn discover(
    kind: BrowserKind,
    home: &Path,
    exists: &dyn Fn(&Path) -> bool,
) -> Result<PathBuf, Vec<PathBuf>> {
    let checked = candidates(kind, home);
    checked
        .iter()
        .find(|path| exists(path))
        .cloned()
        .ok_or(checked)
}

pub(crate) struct BrowserGuard {
    profile: Mutex<Option<TempDir>>,
    executable: PathBuf,
}

impl BrowserGuard {
    pub(crate) fn new(executable: PathBuf) -> io::Result<(Arc<Self>, PathBuf)> {
        let profile = tempfile::Builder::new()
            .prefix("tempest-browser-")
            .permissions(Permissions::from_mode(0o700))
            .tempdir_in(std::env::temp_dir().canonicalize()?)?;
        let path = profile.path().to_owned();
        Ok((
            Arc::new(Self {
                profile: Mutex::new(Some(profile)),
                executable,
            }),
            path,
        ))
    }

    /// Schedule the immediate kill without enumerating processes on the caller's thread.
    pub(crate) fn signal(self: &Arc<Self>) {
        let guard = Arc::clone(self);
        let _ = thread::Builder::new().spawn(move || {
            if let Ok(profile) = guard.profile.try_lock()
                && let Some(profile) = profile.as_ref()
            {
                signal_profile(profile.path(), &guard.executable);
            }
        });
    }

    /// Run on the supervisor after the adapter can no longer spawn a browser.
    pub(crate) fn finish(&self) {
        let mut profile = self.profile.lock().unwrap();
        if let Some(profile) = profile.take() {
            finish_profile(profile, &self.executable);
        }
    }
}

impl Drop for BrowserGuard {
    fn drop(&mut self) {
        if let Some(profile) = self.profile.get_mut().unwrap().take() {
            let executable = std::mem::take(&mut self.executable);
            let _ = thread::Builder::new().spawn(move || finish_profile(profile, &executable));
        }
    }
}

fn lock_pid(profile: &Path) -> Option<Pid> {
    let lock = fs::read_link(profile.join("SingletonLock")).ok()?;
    let (_, pid) = lock.file_name()?.to_str()?.rsplit_once('-')?;
    let pid: u32 = pid.parse().ok()?;
    (pid > 0).then(|| Pid::from_u32(pid))
}

fn matches_profile(process: &Process, executable: &Path, lock: Option<Pid>, flag: &OsStr) -> bool {
    process.status() != ProcessStatus::Zombie
        && process.exe() == Some(executable)
        && (lock == Some(process.pid()) || process.cmd().iter().any(|arg| arg == flag))
}

fn signal_profile(profile: &Path, executable: &Path) -> bool {
    let lock = lock_pid(profile);
    let mut flag = OsString::from("--user-data-dir=");
    flag.push(profile);
    let identity = ProcessRefreshKind::new()
        .with_cmd(UpdateKind::Always)
        .with_exe(UpdateKind::Always);
    let mut system = System::new();
    system.refresh_processes_specifics(ProcessesToUpdate::All, identity);
    let targets: Vec<_> = system
        .processes()
        .values()
        .filter(|process| matches_profile(process, executable, lock, &flag))
        .map(|process| (process.pid(), process.start_time()))
        .collect();
    let mut running = false;
    for (pid, started) in targets {
        // Recheck the executable and the process identity before signaling this PID.
        system.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), identity);
        if let Some(process) = system.process(pid)
            && process.start_time() == started
            && matches_profile(process, executable, lock, &flag)
        {
            running = true;
            process.kill_with(Signal::Kill);
        }
    }
    running
}

fn finish_profile(profile: TempDir, executable: &Path) {
    let deadline = Instant::now() + Duration::from_secs(1);
    while signal_profile(profile.path(), executable) {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        thread::sleep(remaining.min(Duration::from_millis(10)));
    }
    drop(profile);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SessionError;
    use std::os::unix::fs::symlink;
    use tempest_process::{Event, ExitStatus, Running, Spec, spawn};

    const WAIT: Duration = Duration::from_secs(2);

    #[test]
    fn chrome_candidates_run_stable_canary_chromium_under_both_roots() {
        let paths = candidates(BrowserKind::Chrome, Path::new("/home"));
        assert_eq!(
            paths,
            [
                "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
                "/Applications/Google Chrome Canary.app/Contents/MacOS/Google Chrome Canary",
                "/Applications/Chromium.app/Contents/MacOS/Chromium",
                "/home/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
                "/home/Applications/Google Chrome Canary.app/Contents/MacOS/Google Chrome Canary",
                "/home/Applications/Chromium.app/Contents/MacOS/Chromium",
            ]
            .map(PathBuf::from)
        );
    }

    #[test]
    fn edge_candidates_run_stable_beta_dev_canary_under_both_roots() {
        let paths = candidates(BrowserKind::Edge, Path::new("/home"));
        assert_eq!(
            paths,
            [
                "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
                "/Applications/Microsoft Edge Beta.app/Contents/MacOS/Microsoft Edge Beta",
                "/Applications/Microsoft Edge Dev.app/Contents/MacOS/Microsoft Edge Dev",
                "/Applications/Microsoft Edge Canary.app/Contents/MacOS/Microsoft Edge Canary",
                "/home/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
                "/home/Applications/Microsoft Edge Beta.app/Contents/MacOS/Microsoft Edge Beta",
                "/home/Applications/Microsoft Edge Dev.app/Contents/MacOS/Microsoft Edge Dev",
                "/home/Applications/Microsoft Edge Canary.app/Contents/MacOS/Microsoft Edge Canary",
            ]
            .map(PathBuf::from)
        );
    }

    #[test]
    fn discovery_returns_the_first_existing_candidate() {
        let found = discover(BrowserKind::Chrome, Path::new("/home"), &|path| {
            !path.ends_with("Google Chrome")
        });
        assert_eq!(
            found.unwrap(),
            Path::new("/Applications/Google Chrome Canary.app/Contents/MacOS/Google Chrome Canary")
        );
    }

    #[test]
    fn discovery_failure_lists_every_checked_path() {
        let home = Path::new("/home");
        let paths = Mutex::new(Vec::new());
        let checked = discover(BrowserKind::Edge, home, &|path| {
            paths.lock().unwrap().push(path.to_owned());
            false
        })
        .unwrap_err();
        assert_eq!(checked, paths.into_inner().unwrap());
        assert_eq!(checked, candidates(BrowserKind::Edge, home));
    }

    #[test]
    fn the_not_found_message_names_the_browser_and_its_paths() {
        let home = Path::new("/home");
        for browser in [BrowserKind::Chrome, BrowserKind::Edge] {
            let checked = discover(browser, home, &|_| false).unwrap_err();
            let message = SessionError::BrowserNotFound {
                browser,
                checked: checked.clone(),
            }
            .to_string();
            assert!(message.starts_with(&format!("{} was not found. Checked:", browser.label())));
            for path in checked {
                assert!(message.contains(path.to_str().unwrap()), "{message}");
            }
            assert!(message.ends_with(&format!(
                "choose {} in the configuration.",
                browser.alternative().label()
            )));
        }
    }

    #[test]
    fn the_lock_pid_is_read_after_the_last_dash() {
        let profile = tempfile::tempdir().unwrap();
        symlink(
            "host-with-dashes-1234",
            profile.path().join("SingletonLock"),
        )
        .unwrap();
        assert_eq!(lock_pid(profile.path()), Some(Pid::from_u32(1234)));
    }

    fn profile() -> (Arc<BrowserGuard>, PathBuf) {
        BrowserGuard::new(Path::new("/bin/sleep").canonicalize().unwrap()).unwrap()
    }

    fn sleeper(profile: &Path, profile_arg: bool) -> (Running, Pid) {
        let name = if profile_arg {
            format!("--user-data-dir={}", profile.display())
        } else {
            "sleep".to_owned()
        };
        let process = spawn(&Spec {
            program: "/bin/bash".into(),
            args: [
                "-c",
                "printf '%s\n' \"$$\"; exec -a \"$1\" /bin/sleep 600",
                "tempest-browser-test",
                &name,
            ]
            .map(OsString::from)
            .into(),
            cwd: profile.to_owned(),
            env: Vec::new(),
            env_remove: Vec::new(),
        })
        .unwrap();
        let Event::Stdout(bytes) = process.events().recv_timeout(WAIT).unwrap() else {
            panic!("the sleeper did not report its PID");
        };
        let pid = Pid::from_u32(std::str::from_utf8(&bytes).unwrap().trim().parse().unwrap());
        let sleep = Path::new("/bin/sleep").canonicalize().unwrap();
        let deadline = Instant::now() + WAIT;
        let mut system = System::new();
        loop {
            system.refresh_processes_specifics(
                ProcessesToUpdate::Some(&[pid]),
                ProcessRefreshKind::new()
                    .with_exe(UpdateKind::Always)
                    .with_cmd(UpdateKind::Always),
            );
            if system.process(pid).is_some_and(|process| {
                process.exe() == Some(&sleep)
                    && process.status() != ProcessStatus::Zombie
                    && process
                        .cmd()
                        .first()
                        .is_some_and(|arg| arg == OsStr::new(&name))
            }) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "the sleeper did not exec or exited early"
            );
            thread::yield_now();
        }
        (process, pid)
    }

    #[test]
    fn the_guard_terminates_the_locked_process_and_removes_the_profile() {
        let (guard, profile) = profile();
        let (process, pid) = sleeper(&profile, false);
        symlink(format!("test-host-{pid}"), profile.join("SingletonLock")).unwrap();
        assert_eq!(
            fs::metadata(&profile).unwrap().permissions().mode() & 0o777,
            0o700
        );
        guard.finish();
        assert!(matches!(
            process.events().recv_timeout(WAIT),
            Ok(Event::Exited(ExitStatus::Signal(9)))
        ));
        assert!(!profile.exists());
    }

    #[test]
    fn the_guard_kills_a_profile_process_that_has_not_written_its_lock_yet() {
        let (guard, profile) = profile();
        let (process, _) = sleeper(&profile, true);
        assert!(lock_pid(&profile).is_none());
        guard.finish();
        assert!(matches!(
            process.events().recv_timeout(WAIT),
            Ok(Event::Exited(ExitStatus::Signal(9)))
        ));
        assert!(!profile.exists());
    }

    #[test]
    fn the_guard_leaves_a_process_with_another_executable_alone() {
        let (guard, profile) = BrowserGuard::new("/bin/cat".into()).unwrap();
        let (process, pid) = sleeper(&profile, true);
        symlink(format!("test-host-{pid}"), profile.join("SingletonLock")).unwrap();
        guard.finish();
        assert!(!profile.exists());
        assert!(
            std::process::Command::new("/bin/kill")
                .args(["-0", &pid.to_string()])
                .status()
                .unwrap()
                .success()
        );
        assert!(process.killer().kill());
        assert!(matches!(
            process.events().recv_timeout(WAIT),
            Ok(Event::Exited(ExitStatus::Signal(15)))
        ));
    }

    #[test]
    fn the_guard_without_a_lock_only_removes_the_profile() {
        let (guard, profile) = profile();
        guard.finish();
        assert!(!profile.exists());
    }

    #[test]
    fn reaping_twice_is_harmless() {
        let (guard, profile) = profile();
        guard.finish();
        guard.finish();
        assert!(!profile.exists());
    }

    #[test]
    fn the_browser_is_reaped_before_the_session_end_event() {
        use crate::fake::FakeAdapter;
        use crate::session::{Start, Transport};
        use crate::{EndReason, Session, SessionEvent};
        use serde_json::json;
        use tempest_project::TrustStore;

        let project = tempfile::tempdir().unwrap();
        let support = tempfile::tempdir().unwrap();
        TrustStore::load(support.path())
            .trust(project.path())
            .unwrap();
        for request_shutdown in [false, true] {
            let (guard, profile) = profile();
            let (process, _) = sleeper(&profile, true);
            let (fake, connect) = FakeAdapter::new();
            let (session, events) = Session::start(
                Transport {
                    connect,
                    process: None,
                    socket_dir: None,
                    js_debug: true,
                    browser: Some(guard),
                },
                Start {
                    adapter_id: "pwa-chrome",
                    request: "launch",
                    arguments: json!({"type": "pwa-chrome"}),
                    breakpoints: Vec::new(),
                    exception_filters: Vec::new(),
                    project_root: project.path().canonicalize().unwrap(),
                    trust_directory: support.path().to_owned(),
                },
            )
            .unwrap();
            fake.connection(0).wait_for("launch");
            if request_shutdown {
                session.shutdown_handle().request();
            } else {
                drop(session);
            }
            let deadline = Instant::now() + WAIT;
            loop {
                let event = events
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    .unwrap();
                if let SessionEvent::Ended { reason } = event {
                    assert_eq!(reason, EndReason::Disconnected);
                    break;
                }
            }
            assert!(
                !profile.exists(),
                "session ended before removing its profile"
            );
            assert!(matches!(
                process.events().recv_timeout(WAIT),
                Ok(Event::Exited(ExitStatus::Signal(9)))
            ));
        }
    }
}

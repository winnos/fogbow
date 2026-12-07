use std::{
    env,
    ffi::OsString,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};

use futures::{
    FutureExt,
    channel::oneshot,
    future::{BoxFuture, Shared},
};
use gpui::{App, Global};

use crate::state::run_environment::{DEADLINE, Resolution, resolve};

pub(crate) type Lookup = Shared<BoxFuture<'static, Resolution>>;

#[derive(Clone)]
pub(crate) struct Probe {
    cancelled: Arc<AtomicBool>,
    lookup: Lookup,
}

impl Probe {
    pub(crate) fn stop(self) -> Option<BoxFuture<'static, ()>> {
        if self.lookup.clone().now_or_never().is_some() {
            return None;
        }
        self.cancelled.store(true, Ordering::Release);
        Some(self.lookup.map(|_| ()).boxed())
    }
}

#[derive(Default)]
struct RunEnvironment {
    probe: Option<Probe>,
    #[cfg(test)]
    probe_for_test: Option<(PathBuf, PathBuf)>,
}

impl Global for RunEnvironment {}

impl RunEnvironment {
    fn get(&mut self, owner: &mut Option<Probe>, start: impl FnOnce() -> Probe) -> Lookup {
        if let Some(probe) = &self.probe
            && !probe.cancelled.load(Ordering::Acquire)
        {
            return probe.lookup.clone();
        }
        let probe = start();
        let lookup = probe.lookup.clone();
        *owner = Some(probe.clone());
        self.probe = Some(probe);
        lookup
    }
}

pub(crate) fn path(injected: Option<&OsString>, owner: &mut Option<Probe>, cx: &mut App) -> Lookup {
    if let Some(path) = injected {
        return futures::future::ready(Resolution {
            path: path.clone(),
            used_fallback: false,
        })
        .boxed()
        .shared();
    }
    if !cx.has_global::<RunEnvironment>() {
        cx.set_global(RunEnvironment::default());
    }
    let environment = cx.global_mut::<RunEnvironment>();
    #[cfg(test)]
    let probe_for_test = environment.probe_for_test.clone();
    environment.get(owner, || {
        let fallback = env::var_os("PATH").unwrap_or_default();
        let shell = env::var_os("SHELL")
            .filter(|shell| !shell.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(if cfg!(target_os = "macos") {
                    "/bin/zsh"
                } else {
                    "/bin/sh"
                })
            });
        let home = env::home_dir();
        let deadline = DEADLINE;
        #[cfg(test)]
        let (shell, home, deadline) = probe_for_test
            .map_or((shell, home, deadline), |(shell, home)| {
                (shell, Some(home), std::time::Duration::from_secs(30))
            });
        let (send, receive) = oneshot::channel();
        let system_path = fallback.clone();
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = Arc::clone(&cancelled);
        thread::spawn(move || {
            let _ = send.send(resolve(
                &shell,
                home.as_deref(),
                system_path,
                deadline,
                &worker_cancelled,
            ));
        });
        let lookup = async move {
            receive.await.unwrap_or(Resolution {
                path: fallback,
                used_fallback: true,
            })
        }
        .boxed()
        .shared();
        Probe { cancelled, lookup }
    })
}

#[cfg(test)]
mod tests {
    use crate::{
        project_switch::OpenRecentProject,
        run_tests::{Fixture, wait},
    };
    use gpui::TestAppContext;
    use std::{
        fs, io,
        os::unix::fs::PermissionsExt,
        time::{Duration, Instant},
    };

    use super::*;

    struct ProbeFixture {
        directory: tempfile::TempDir,
        lookup: Lookup,
    }

    impl ProbeFixture {
        fn start(fixture: &Fixture, cx: &mut TestAppContext) -> Self {
            let directory = tempfile::tempdir().unwrap();
            let shell = directory.path().join("login-shell");
            fs::write(
                &shell,
                concat!(
                    "#!/bin/sh\n",
                    "/bin/sleep 60 &\n",
                    "child=$!\n",
                    "printf '%s %s\\n' \"$$\" \"$child\" > probe.pid\n",
                    "wait \"$child\"\n",
                ),
            )
            .unwrap();
            fs::set_permissions(&shell, fs::Permissions::from_mode(0o755)).unwrap();
            cx.update(|app| {
                app.set_global(RunEnvironment {
                    probe_for_test: Some((shell, directory.path().to_owned())),
                    ..Default::default()
                });
            });
            fixture
                .view(cx)
                .update(cx, |view, _| view.run_environment = None);
            fixture.start("build", cx).unwrap();
            let lookup = cx.read(|app| {
                app.global::<RunEnvironment>()
                    .probe
                    .as_ref()
                    .unwrap()
                    .lookup
                    .clone()
            });
            let probe = Self { directory, lookup };
            wait(cx, |_| probe.pids().is_some());
            assert!(probe.pids().unwrap().into_iter().all(alive));
            probe
        }

        fn pids(&self) -> Option<[libc::pid_t; 3]> {
            let text = fs::read_to_string(self.directory.path().join("probe.pid")).ok()?;
            let (leader, child) = text.strip_suffix('\n')?.split_once(' ')?;
            let leader: libc::pid_t = leader.parse().ok()?;
            let child = child.parse().ok()?;
            (leader > 1 && child > 1).then_some([leader, -leader, child])
        }
    }

    impl Drop for ProbeFixture {
        fn drop(&mut self) {
            let deadline = Instant::now() + Duration::from_secs(3);
            while self.pids().is_none()
                && self.lookup.clone().now_or_never().is_none()
                && Instant::now() < deadline
            {
                thread::sleep(Duration::from_millis(5));
            }
            if let Some(pids) = self.pids() {
                for pid in pids.into_iter().filter(|&pid| alive(pid)) {
                    unsafe { libc::kill(pid, libc::SIGKILL) };
                }
            }
            futures::executor::block_on(self.lookup.clone());
        }
    }

    fn alive(pid: libc::pid_t) -> bool {
        (unsafe { libc::kill(pid, 0) }) == 0
            || io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
    }

    #[gpui::test]
    fn a_login_shell_path_probe_is_reaped_before_quit_returns(cx: &mut TestAppContext) {
        let fixture = Fixture::new(cx, true);
        let probe = ProbeFixture::start(&fixture, cx);
        cx.quit();
        assert_eq!(
            probe.pids().unwrap().map(alive),
            [false; 3],
            "PATH probe PID, process group or descendant survived quit"
        );
    }

    #[gpui::test]
    fn a_login_shell_path_probe_is_reaped_before_project_replacement(cx: &mut TestAppContext) {
        let fixture = Fixture::new(cx, true);
        let probe = ProbeFixture::start(&fixture, cx);
        cx.update(|app| {
            app.dispatch_action(&OpenRecentProject {
                path: fixture.next.clone(),
            })
        });
        wait(cx, |cx| {
            fixture.view(cx).read_with(cx, |view, _| {
                view.project_root.as_ref() == Some(&fixture.next)
            })
        });
        assert_eq!(
            probe.pids().unwrap().map(alive),
            [false; 3],
            "PATH probe PID, process group or descendant survived project replacement"
        );
        cx.quit();
    }

    #[test]
    fn resolution_happens_once_for_concurrent_requests() {
        let mut shared = RunEnvironment::default();
        let (send, receive) = oneshot::channel();
        let mut owner = None;
        let first = shared.get(&mut owner, || Probe {
            cancelled: Arc::new(AtomicBool::new(false)),
            lookup: async { receive.await.unwrap() }.boxed().shared(),
        });
        let second = shared.get(&mut None, || {
            panic!("a second request started another lookup")
        });
        assert!(first.peek().is_none());
        assert!(second.peek().is_none());
        let path = Resolution {
            path: "/resolved".into(),
            used_fallback: false,
        };
        send.send(path.clone()).unwrap();
        let (one, two) = futures::executor::block_on(futures::future::join(first, second));
        assert_eq!(one, path);
        assert_eq!(two, path);
    }
}

#[path = "terminal_input_tests.rs"]
mod input;
#[path = "terminal_selection_tests.rs"]
mod selection;

use crate::{
    actions,
    foundation::Foundation,
    project_switch,
    state::{dock::ToolWindowId, settings::Settings, terminal::Paint, theme::Appearance},
    terminal::Environment,
    theme_adapter::{ThemeAdapter, register_fonts},
};
use gpui::{
    AnyWindowHandle, Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext,
    WindowHandle,
};
use gpui_component::Root;
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const JOB: &str = "
    trap '' HUP
    printf '%s\\n' \"$$\" > \"$1.shell\"
    (trap '' HUP; exec /bin/sleep 1000) &
    printf '%s\\n' \"$!\" > \"$1.job\"
    wait
";
const FOREGROUND_JOB: &str = "
    set -m
    trap '' HUP
    /bin/sh -c 'trap \"\" HUP; printf \"%s\\n\" \"$$\" > \"$1.job\"; exec /bin/sleep 1000' job \"$1\"
    :
";

struct Fixture {
    _temp: tempfile::TempDir,
    project: PathBuf,
    next: PathBuf,
    support: PathBuf,
    markers: Vec<PathBuf>,
    window: WindowHandle<Root>,
}

impl Fixture {
    fn new(cx: &mut TestAppContext, trusted: bool) -> Self {
        cx.executor().allow_parking();
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().canonicalize().unwrap();
        let project = path.join("project");
        let next = path.join("next");
        let support = path.join("settings");
        fs::create_dir(&project).unwrap();
        fs::create_dir(&next).unwrap();
        if trusted {
            tempest_project::TrustStore::load(&support)
                .trust(&project)
                .unwrap();
        }
        cx.update(|app| {
            gpui_component::init(app);
            register_fonts(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
            app.bind_keys(actions::key_bindings(app));
            project_switch::install(support.clone(), &project, |_| {}, app);
        });
        let window = cx.add_window(|window, cx| {
            let view = project_switch::build_root(
                window,
                cx,
                project.clone(),
                None,
                support.clone(),
                Ok(Settings::default()),
            );
            window.activate_window();
            Root::new(view, window, cx)
        });
        cx.run_until_parked();
        Self {
            _temp: temp,
            project,
            next,
            support,
            markers: Vec::new(),
            window,
        }
    }

    fn view(&self, cx: &mut TestAppContext) -> Entity<Foundation> {
        self.window.root(cx).unwrap().read_with(cx, |root, _| {
            root.view().clone().downcast::<Foundation>().unwrap()
        })
    }

    fn inject(&mut self, script: &str, cx: &mut TestAppContext) -> PathBuf {
        self.inject_env(script, Environment::from_app(|_| None, None), cx)
    }

    fn inject_env(
        &mut self,
        script: &str,
        mut env: Environment,
        cx: &mut TestAppContext,
    ) -> PathBuf {
        let marker = self
            .support
            .parent()
            .unwrap()
            .join(format!("spawn-{}", self.markers.len()));
        self.markers.push(marker.clone());
        env.shell = PathBuf::from("/bin/sh");
        env.args = vec![
            "-c".into(),
            format!("printf '%s\\n' \"$$\" > \"$1.shell\"; printf '.\\n' >> \"$1\"; {script}")
                .into(),
            "terminal-fixture".into(),
            marker.clone().into(),
        ];
        self.view(cx)
            .update(cx, |view, _| view.terminal_environment = env);
        marker
    }

    fn open(&self, cx: &mut TestAppContext) {
        self.keys("alt-f12", cx);
    }

    fn keys(&self, keys: &str, cx: &mut TestAppContext) {
        cx.simulate_keystrokes(self.window.into(), keys);
        cx.run_until_parked();
    }

    fn draw(&self, cx: &mut TestAppContext) {
        AnyWindowHandle::from(self.window)
            .update(cx, |_, window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
            })
            .unwrap();
    }

    fn click(&self, selector: &'static str, cx: &mut TestAppContext) {
        self.draw(cx);
        let mut visual = VisualTestContext::from_window(self.window.into(), cx);
        let at = visual.debug_bounds(selector).expect(selector).center();
        visual.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
        visual.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
    }

    fn switch(&self, cx: &TestAppContext) {
        cx.update(|cx| {
            cx.dispatch_action(&project_switch::OpenRecentProject {
                path: self.next.clone(),
            })
        });
    }

    fn session_count(&self, cx: &mut TestAppContext) -> usize {
        self.view(cx).read_with(cx, |view, cx| {
            view.terminal
                .as_ref()
                .map_or(0, |panel| panel.read(cx).sessions.len())
        })
    }

    fn wait_for_job(&self, marker: &Path, cx: &mut TestAppContext) -> Job {
        let mut result = None;
        wait(cx, |_| {
            result = Job::read(marker);
            result.is_some()
        });
        let job = result.unwrap();
        assert!(alive(job.shell) && alive(job.child) && job.group_alive());
        job
    }

    fn grid(&self, cx: &mut TestAppContext) -> std::sync::Arc<crate::grid::Grid> {
        self.view(cx).read_with(cx, |view, cx| {
            let panel = view.terminal.as_ref().unwrap().read(cx);
            panel.sessions[panel.active].grid.clone()
        })
    }

    fn quit(&self, cx: &TestAppContext) {
        cx.quit();
        for marker in &self.markers {
            let pid = read_pid(marker, "shell")
                .unwrap_or_else(|| panic!("missing shell PID marker for {}", marker.display()));
            assert!(!alive(pid), "shell {pid} survived quit");
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let mut killed = Vec::new();
        for marker in &self.markers {
            for extension in ["shell", "job"] {
                if let Some(pid) = read_pid(marker, extension)
                    && alive(pid)
                {
                    // The PTY owner reaps the leader. This also covers test unwinding.
                    unsafe { libc::kill(pid, libc::SIGKILL) };
                    killed.push(pid);
                }
            }
        }
        let deadline = Instant::now() + project_switch::EXIT_LIMIT;
        while killed.iter().copied().any(alive) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        for pid in killed {
            assert!(
                !alive(pid),
                "terminal fixture fallback kill left PID {pid} alive"
            );
        }
    }
}

#[derive(Clone, Copy)]
struct Job {
    shell: libc::pid_t,
    child: libc::pid_t,
    child_group: libc::pid_t,
}

impl Job {
    fn read(marker: &Path) -> Option<Self> {
        let shell = read_pid(marker, "shell")?;
        let child = read_pid(marker, "job")?;
        let child_group = unsafe { libc::getpgid(child) };
        Some(Self {
            shell,
            child,
            child_group,
        })
    }

    fn group_alive(self) -> bool {
        [self.shell, self.child_group]
            .into_iter()
            .any(|group| group > 0 && unsafe { libc::kill(-group, 0) == 0 })
    }

    fn stopped(self) -> bool {
        !alive(self.shell) && !alive(self.child) && !self.group_alive()
    }

    fn assert_stopped(self) {
        assert!(!alive(self.shell), "shell {} survived", self.shell);
        assert!(!alive(self.child), "child {} survived", self.child);
        assert!(!self.group_alive(), "group {} survived", self.shell);
    }
}

fn read_pid(marker: &Path, extension: &str) -> Option<libc::pid_t> {
    fs::read_to_string(marker.with_extension(extension))
        .ok()?
        .trim()
        .parse()
        .ok()
}

fn alive(pid: libc::pid_t) -> bool {
    (unsafe { libc::kill(pid, 0) }) == 0
}

fn wait(cx: &mut TestAppContext, mut check: impl FnMut(&mut TestAppContext) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        cx.run_until_parked();
        if check(cx) {
            return;
        }
        assert!(Instant::now() < deadline, "terminal did not settle");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[gpui::test]
#[should_panic(expected = "missing shell PID marker")]
fn quit_oracle_rejects_a_missing_shell_pid_marker(cx: &mut TestAppContext) {
    let mut f = Fixture::new(cx, true);
    f.inject(":", cx);
    f.quit(cx);
}

#[gpui::test]
fn opening_terminal_starts_one_session_in_the_project_root(cx: &mut TestAppContext) {
    let mut f = Fixture::new(cx, true);
    let marker = f.inject("pwd > \"$1.cwd\"", cx);
    assert!(!marker.exists());
    f.open(cx);
    wait(cx, |_| {
        fs::read_to_string(marker.with_extension("cwd"))
            .is_ok_and(|cwd| cwd.trim() == f.project.to_str().unwrap())
    });
    assert_eq!(f.session_count(cx), 1);
    f.keys("alt-f12 alt-f12", cx);
    assert_eq!(fs::read_to_string(marker).unwrap(), ".\n");
    f.quit(cx);
}

#[gpui::test]
fn shell_output_reaches_the_grid_in_colour(cx: &mut TestAppContext) {
    let mut f = Fixture::new(cx, true);
    f.inject("printf '\\033[31mred\\033[0m\\n'", cx);
    f.open(cx);
    let grid = f.grid(cx);
    wait(cx, |_| {
        grid.emulator
            .lock()
            .snapshot()
            .rows
            .iter()
            .flatten()
            .any(|cell| cell.text == 'r' && cell.fg == Paint::Ansi(1))
    });
    f.quit(cx);
}

#[gpui::test]
fn closing_a_terminal_tab_leaves_no_shell_or_job(cx: &mut TestAppContext) {
    let mut f = Fixture::new(cx, true);
    let marker = f.inject(FOREGROUND_JOB, cx);
    f.open(cx);
    let job = f.wait_for_job(&marker, cx);
    assert_eq!(job.child, job.child_group);
    assert_ne!(job.shell, job.child_group);
    f.click("terminal-close-0", cx);
    assert_eq!(f.session_count(cx), 0);
    wait(cx, |_| job.stopped());
    job.assert_stopped();
}

#[gpui::test]
fn switching_projects_kills_every_terminal_session(cx: &mut TestAppContext) {
    let mut f = Fixture::new(cx, true);
    let first = f.inject(JOB, cx);
    f.open(cx);
    let first = f.wait_for_job(&first, cx);
    let second = f.inject(FOREGROUND_JOB, cx);
    f.click("terminal-add", cx);
    let second = f.wait_for_job(&second, cx);
    assert_eq!(second.child, second.child_group);
    f.switch(cx);
    wait(cx, |cx| {
        f.view(cx)
            .read_with(cx, |view, _| view.project_root.as_ref() == Some(&f.next))
    });
    first.assert_stopped();
    second.assert_stopped();
}

#[gpui::test]
fn quitting_kills_a_session_whose_job_ignores_hangup(cx: &mut TestAppContext) {
    let mut f = Fixture::new(cx, true);
    let marker = f.inject(FOREGROUND_JOB, cx);
    f.open(cx);
    let job = f.wait_for_job(&marker, cx);
    assert_eq!(job.child, job.child_group);
    assert_ne!(job.shell, job.child_group);
    let start = Instant::now();
    cx.quit();
    job.assert_stopped();
    assert!((Duration::from_secs(2)..Duration::from_secs(6)).contains(&start.elapsed()));
}

#[gpui::test]
fn dropping_the_view_kills_terminal_sessions(cx: &mut TestAppContext) {
    let mut f = Fixture::new(cx, true);
    let marker = f.inject(JOB, cx);
    f.open(cx);
    let job = f.wait_for_job(&marker, cx);
    AnyWindowHandle::from(f.window)
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    wait(cx, |_| job.stopped());
    job.assert_stopped();
}

#[gpui::test]
fn quit_returns_within_the_bound_when_an_exit_never_arrives(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.view(cx).update(cx, |view, _| {
        view.child_exits.push(Box::pin(std::future::pending()))
    });
    let start = Instant::now();
    cx.quit();
    assert!(start.elapsed() < Duration::from_secs(6));
}

#[gpui::test]
fn quit_returns_within_the_bound_when_an_exit_tracked_by_an_earlier_switch_never_arrives(
    cx: &mut TestAppContext,
) {
    let _f = Fixture::new(cx, true);
    cx.update(|app| {
        let _ = project_switch::track_exit(Box::pin(std::future::pending()), app);
    });
    let start = Instant::now();
    cx.quit();
    assert!(start.elapsed() < Duration::from_secs(6));
}

#[test]
fn a_pending_exit_is_bounded_by_the_requested_deadline() {
    let limit = Duration::from_millis(20);
    let start = Instant::now();
    project_switch::block_on_exits([std::future::pending()], limit);
    assert!(start.elapsed() >= limit && start.elapsed() < Duration::from_secs(1));
}

#[gpui::test]
fn resizing_the_dock_resizes_the_emulator_and_the_pty(cx: &mut TestAppContext) {
    let mut f = Fixture::new(cx, true);
    let marker = f.inject(
        "
        trap 'stty size > \"$1.size\"' WINCH
        printf '%s\\n' \"$$\" > \"$1.shell\"
        (exec /bin/sleep 1000) &
        printf '%s\\n' \"$!\" > \"$1.job\"
        while kill -0 \"$!\" 2>/dev/null; do wait \"$!\" || :; done
    ",
        cx,
    );
    f.open(cx);
    let job = f.wait_for_job(&marker, cx);
    let grid = f.grid(cx);
    let original = grid.emulator.lock().size();
    let owner = f.view(cx);
    f.window
        .update(cx, |_, window, cx| {
            owner.update(cx, |view, cx| {
                view.resize_dock(
                    view.dock.extent(crate::state::dock::Side::Bottom) - 80.,
                    cx.global::<ThemeAdapter>(),
                    window,
                );
                cx.notify();
            });
        })
        .unwrap();
    f.draw(cx);
    let new = grid.emulator.lock().size();
    assert_ne!(original, new);
    let dimensions = format!("{} {}", new.0, new.1);
    wait(cx, |_| {
        fs::read_to_string(marker.with_extension("size"))
            .is_ok_and(|size| size.trim() == dimensions)
    });
    cx.quit();
    job.assert_stopped();
}

#[gpui::test]
fn no_session_starts_until_terminal_is_opened(cx: &mut TestAppContext) {
    let mut f = Fixture::new(cx, true);
    let marker = f.inject(":", cx);
    f.keys("cmd-4", cx);
    f.draw(cx);
    assert_eq!(f.session_count(cx), 0);
    assert!(!marker.exists());
    f.click("dock-tab-terminal", cx);
    wait(cx, |_| marker.exists());
    assert_eq!(f.session_count(cx), 1);
    f.quit(cx);
}

#[gpui::test]
fn a_restored_dock_on_terminal_starts_no_shell_after_a_project_switch(cx: &mut TestAppContext) {
    let mut f = Fixture::new(cx, true);
    let source = f.inject(":", cx);
    f.open(cx);
    wait(cx, |_| source.exists());
    let destination = f.inject(":", cx);
    f.switch(cx);
    wait(cx, |cx| {
        f.view(cx)
            .read_with(cx, |view, _| view.project_root.as_ref() == Some(&f.next))
    });
    f.draw(cx);
    f.view(cx).read_with(cx, |view, _| {
        assert!(view.dock.showing(ToolWindowId::Terminal));
    });
    assert_eq!(f.session_count(cx), 0);
    assert!(!destination.exists());
    assert!(!destination.with_extension("shell").exists());
    // This environment was configured for a session that must never start.
    assert_eq!(f.markers.pop().as_ref(), Some(&destination));
    f.quit(cx);
}

#[gpui::test]
fn an_untrusted_project_shows_the_notice_before_the_first_session_starts(cx: &mut TestAppContext) {
    let mut f = Fixture::new(cx, false);
    let marker = f.inject(":", cx);
    let owner = f.view(cx);
    f.window
        .update(cx, |_, window, cx| {
            owner.update(cx, |view, cx| {
                view.dialog = None;
                view.toggle_tool_window(ToolWindowId::Terminal, window, cx);
            });
        })
        .unwrap();
    f.draw(cx);
    let mut visual = VisualTestContext::from_window(f.window.into(), cx);
    assert!(visual.debug_bounds("terminal-untrusted").is_some());
    assert!(!marker.exists());
    f.click("terminal-new", cx);
    wait(cx, |_| marker.exists());
    assert_eq!(f.session_count(cx), 1);
    assert!(visual.debug_bounds("terminal-untrusted").is_some());
    f.quit(cx);
}

#[gpui::test]
fn the_shell_gets_a_utf8_locale_when_the_app_has_none(cx: &mut TestAppContext) {
    let mut f = Fixture::new(cx, true);
    let env = Environment::from_app(|_| None, Some("unsupported-locale".into()));
    assert_eq!(env.args, ["-i", "-l"]);
    let marker = f.inject_env(
        "printf '%s\\n' \"$LANG\" \"$LC_CTYPE\" \"$TERM_PROGRAM\" > \"$1.locale\"",
        env,
        cx,
    );
    f.open(cx);
    wait(cx, |_| {
        fs::read_to_string(marker.with_extension("locale"))
            .is_ok_and(|locale| locale == "en_US.UTF-8\nen_US.UTF-8\nTempest\n")
    });
    f.quit(cx);
}

#[gpui::test]
fn a_device_attributes_query_is_answered_on_the_pty(cx: &mut TestAppContext) {
    let mut f = Fixture::new(cx, true);
    let marker = f.inject(
        "
        stty raw -echo
        printf '\\033[c'
        exec dd bs=1 count=5 of=\"$1.reply\" 2>/dev/null
    ",
        cx,
    );
    f.open(cx);
    wait(cx, |_| {
        fs::read(marker.with_extension("reply")).is_ok_and(|reply| reply == b"\x1b[?6c")
    });
    f.quit(cx);
}

#[gpui::test]
fn ctrl_alt_arrows_reach_the_shell_inside_terminal(cx: &mut TestAppContext) {
    let mut f = Fixture::new(cx, true);
    let marker = f.inject(
        r#"
        stty raw -echo
        touch "$1.ready"
        exec dd bs=1 count=24 of="$1.arrows" 2>/dev/null
        "#,
        cx,
    );
    f.open(cx);
    wait(cx, |_| marker.with_extension("ready").exists());
    let extent = |cx: &mut TestAppContext| {
        f.view(cx).read_with(cx, |view, _| {
            view.dock.extent(crate::state::dock::Side::Bottom)
        })
    };
    let height = extent(cx);
    f.keys("ctrl-alt-left ctrl-alt-right ctrl-alt-up ctrl-alt-down", cx);
    wait(cx, |_| {
        fs::read(marker.with_extension("arrows"))
            .is_ok_and(|bytes| bytes == b"\x1b[1;7D\x1b[1;7C\x1b[1;7A\x1b[1;7B")
    });
    assert_eq!(extent(cx), height);
    f.quit(cx);
}

const INSPECTOR_BANNER: &[u8] = b"Debugger listening on ws://127.0.0.1:9333/inspector\r\n";
const SECOND_INSPECTOR_BANNER: &[u8] = b"Debugger listening on ws://127.0.0.1:9444/inspector\r\n";
const OFFER_STRIP: &str = "terminal-debugger-offer";
const ATTACH_BUTTON: &str = "terminal-attach-debugger";
const DISMISS_BUTTON: &str = "terminal-debugger-offer-dismiss";

#[test]
fn a_new_offer_reports_a_change_even_when_the_terminal_grid_is_dirty() {
    use crate::{state::terminal::Emulator, terminal::Session};
    use tempest_process::pty::Event;

    let session = Session::scene("zsh", Emulator::new(10, 108, false));
    assert!(session.grid.dirty.mark());
    assert!(!session.inject_pty_event(Event::Output(b"ordinary output\r\n".to_vec())));
    assert!(session.inject_pty_event(Event::Output(INSPECTOR_BANNER.to_vec())));
    assert!(!session.inject_pty_event(Event::Output(INSPECTOR_BANNER.to_vec())));
    assert!(!session.grid.dirty.mark());
}

fn synthetic_terminal(f: &Fixture, transcripts: &[&[u8]], cx: &mut TestAppContext) {
    let owner = f.view(cx);
    owner.update(cx, |view, cx| {
        view.terminal_panel(cx).update(cx, |panel, cx| {
            panel.sessions = transcripts
                .iter()
                .enumerate()
                .map(|(index, bytes)| {
                    crate::terminal::Session::scene_with_output(
                        &format!("zsh {}", index + 1),
                        crate::state::terminal::Emulator::new(10, 108, false),
                        bytes,
                    )
                })
                .collect();
            panel.active = 0;
            cx.notify();
        });
    });
    show_terminal(f, cx);
}

fn show_terminal(f: &Fixture, cx: &mut TestAppContext) {
    let owner = f.view(cx);
    f.window
        .update(cx, |_, window, cx| {
            owner.update(cx, |view, cx| {
                view.show_tool_window(ToolWindowId::Terminal, window, cx);
            });
        })
        .unwrap();
    f.draw(cx);
}

fn has_terminal_selector(f: &Fixture, selector: &'static str, cx: &mut TestAppContext) -> bool {
    f.draw(cx);
    VisualTestContext::from_window(f.window.into(), cx)
        .debug_bounds(selector)
        .is_some()
}

fn inject_pty_event(f: &Fixture, event: tempest_process::pty::Event, cx: &mut TestAppContext) {
    f.view(cx).update(cx, |view, cx| {
        view.terminal_panel(cx).update(cx, |panel, cx| {
            panel.sessions[panel.active].inject_pty_event(event);
            cx.notify();
        });
    });
}

fn start_synthetic_attach(f: &Fixture, port: u16, cx: &mut TestAppContext) {
    let owner = f.view(cx);
    f.window
        .update(cx, |_, window, cx| {
            owner.update(cx, |view, cx| {
                view.start_attach("127.0.0.1".into(), port, window, cx)
                    .unwrap();
            });
        })
        .unwrap();
    show_terminal(f, cx);
}

#[gpui::test]
fn a_banner_in_terminal_output_shows_the_attach_strip(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    synthetic_terminal(&f, &[INSPECTOR_BANNER], cx);
    assert!(has_terminal_selector(&f, OFFER_STRIP, cx));
    assert!(has_terminal_selector(&f, ATTACH_BUTTON, cx));
    assert!(has_terminal_selector(&f, DISMISS_BUTTON, cx));
}

#[gpui::test]
fn clicking_attach_debugger_starts_an_attach_to_the_banner_port(cx: &mut TestAppContext) {
    use crate::state::debug::{DebugCommand, LaunchKind};

    let f = Fixture::new(cx, true);
    synthetic_terminal(&f, &[INSPECTOR_BANNER], cx);
    f.click(ATTACH_BUTTON, cx);
    f.view(cx).read_with(cx, |view, _| {
        let [DebugCommand::Launch(request)] = view.debug_commands() else {
            panic!("expected one debugger attach");
        };
        assert_eq!(
            request.target,
            LaunchKind::Attach {
                host: "127.0.0.1".into(),
                port: 9333,
            }
        );
    });
}

#[gpui::test]
fn the_strip_follows_the_active_terminal_session(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    synthetic_terminal(&f, &[INSPECTOR_BANNER, b"ordinary output\r\n"], cx);
    assert!(has_terminal_selector(&f, OFFER_STRIP, cx));
    f.click("terminal-tab-1", cx);
    assert!(!has_terminal_selector(&f, OFFER_STRIP, cx));
    f.click("terminal-tab-0", cx);
    assert!(has_terminal_selector(&f, OFFER_STRIP, cx));
}

#[gpui::test]
fn dismissing_hides_the_strip_until_a_new_banner(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    synthetic_terminal(&f, &[INSPECTOR_BANNER], cx);
    f.click(DISMISS_BUTTON, cx);
    assert!(!has_terminal_selector(&f, OFFER_STRIP, cx));
    inject_pty_event(
        &f,
        tempest_process::pty::Event::Output(b"log\r\n".to_vec()),
        cx,
    );
    assert!(!has_terminal_selector(&f, OFFER_STRIP, cx));
    inject_pty_event(
        &f,
        tempest_process::pty::Event::Output(SECOND_INSPECTOR_BANNER.to_vec()),
        cx,
    );
    assert!(has_terminal_selector(&f, OFFER_STRIP, cx));
}

#[gpui::test]
fn the_attach_button_is_disabled_while_a_session_is_live(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    synthetic_terminal(&f, &[INSPECTOR_BANNER], cx);
    start_synthetic_attach(&f, 9444, cx);
    f.click(ATTACH_BUTTON, cx);
    f.view(cx).read_with(cx, |view, _| {
        assert_eq!(view.debug_commands().len(), 1);
        assert!(view.debug.controller.failure.is_none());
    });
}

#[gpui::test]
fn the_strip_hides_while_attached_to_its_target(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    synthetic_terminal(&f, &[INSPECTOR_BANNER], cx);
    assert!(has_terminal_selector(&f, OFFER_STRIP, cx));
    start_synthetic_attach(&f, 9333, cx);
    assert!(has_terminal_selector(&f, "terminal-grid", cx));
    assert!(!has_terminal_selector(&f, OFFER_STRIP, cx));
    f.view(cx).update(cx, |view, cx| {
        view.debug_inject(
            tempest_dap::SessionEvent::Ended {
                reason: tempest_dap::EndReason::Disconnected,
            },
            cx,
        );
    });
    assert!(has_terminal_selector(&f, OFFER_STRIP, cx));
}

#[gpui::test]
fn the_strip_paints_in_both_themes(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    synthetic_terminal(&f, &[INSPECTOR_BANNER], cx);
    for appearance in [Appearance::Dark, Appearance::Light] {
        cx.update(|cx| cx.set_global(ThemeAdapter::new(appearance)));
        f.draw(cx);
        let mut visual = VisualTestContext::from_window(f.window.into(), cx);
        let tabs = visual.debug_bounds("terminal-tab-0").unwrap();
        let strip = visual.debug_bounds(OFFER_STRIP).unwrap();
        let grid = visual.debug_bounds("terminal-grid").unwrap();
        assert!(tabs.bottom() <= strip.top());
        assert!(strip.bottom() <= grid.top());
        assert!(visual.debug_bounds(ATTACH_BUTTON).is_some());
        assert!(visual.debug_bounds(DISMISS_BUTTON).is_some());
    }
}

#[gpui::test]
fn the_offer_clears_when_the_terminal_process_exits(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    synthetic_terminal(&f, &[INSPECTOR_BANNER], cx);
    assert!(has_terminal_selector(&f, OFFER_STRIP, cx));
    inject_pty_event(
        &f,
        tempest_process::pty::Event::Exited(tempest_process::ExitStatus::Code(0)),
        cx,
    );
    assert!(has_terminal_selector(&f, "terminal-grid", cx));
    assert!(!has_terminal_selector(&f, OFFER_STRIP, cx));
}

#[gpui::test]
fn the_offer_clears_when_the_foreground_job_returns_to_the_shell(cx: &mut TestAppContext) {
    use crate::terminal::Input;
    use tempest_process::pty::Event;

    let f = Fixture::new(cx, true);
    synthetic_terminal(&f, &[b""], cx);
    let view = f.view(cx);
    let (input, writes) = std::sync::mpsc::channel();
    let node_group = 7101;
    let shell_group = 7100;
    view.update(cx, |view, cx| {
        view.terminal_panel(cx).update(cx, |panel, cx| {
            let shell = &mut panel.sessions[panel.active];
            shell.input = Some(input);
            shell
                .inject_pty_event_with_foreground(Event::Output(INSPECTOR_BANNER.to_vec()), || {
                    Some(node_group)
                });
            cx.notify();
        });
    });
    assert!(has_terminal_selector(&f, OFFER_STRIP, cx));

    let window = f.window.into();
    cx.dispatch_action(window, actions::DebugAttach);
    cx.run_until_parked();
    let offer_in_picker = |cx: &TestAppContext| {
        view.read_with(cx, |view, _| {
            view.popup
                .as_ref()
                .unwrap()
                .state
                .items
                .iter()
                .any(|row| row.text == "zsh 1 · 127.0.0.1:9333")
        })
    };
    assert!(offer_in_picker(cx));
    view.update(cx, |view, cx| {
        view.terminal_panel(cx).update(cx, |panel, cx| {
            let shell = &panel.sessions[panel.active];
            shell.inject_pty_event_with_foreground(Event::Output(b"zsh% ".to_vec()), || {
                Some(shell_group)
            });
            shell.write(b"echo alive\n".to_vec());
            cx.notify();
        });
    });
    cx.run_until_parked();
    let offer_listed = offer_in_picker(cx);
    cx.simulate_keystrokes(window, "escape");
    assert!(has_terminal_selector(&f, "terminal-grid", cx));
    assert!(matches!(writes.try_recv(), Ok(Input::Bytes(bytes)) if bytes == b"echo alive\n"));
    assert_eq!(
        (has_terminal_selector(&f, OFFER_STRIP, cx), offer_listed),
        (false, false),
        "the returned shell kept the inspector offer in the strip or picker"
    );
}

#[gpui::test]
fn a_background_inspector_offer_survives_foreground_output(cx: &mut TestAppContext) {
    use tempest_process::pty::Event;

    let f = Fixture::new(cx, true);
    synthetic_terminal(&f, &[b""], cx);
    let view = f.view(cx);
    let shell_group = 7100;
    view.update(cx, |view, cx| {
        view.terminal_panel(cx).update(cx, |panel, cx| {
            let shell = &panel.sessions[panel.active];
            shell.set_shell_group(shell_group);
            shell
                .inject_pty_event_with_foreground(Event::Output(INSPECTOR_BANNER.to_vec()), || {
                    Some(shell_group)
                });
            cx.notify();
        });
    });
    assert!(has_terminal_selector(&f, OFFER_STRIP, cx));

    let window = f.window.into();
    cx.dispatch_action(window, actions::DebugAttach);
    cx.run_until_parked();
    let offer_in_picker = |cx: &TestAppContext| {
        view.read_with(cx, |view, _| {
            view.popup
                .as_ref()
                .unwrap()
                .state
                .items
                .iter()
                .any(|row| row.text == "zsh 1 · 127.0.0.1:9333")
        })
    };
    assert!(offer_in_picker(cx));
    view.update(cx, |view, cx| {
        view.terminal_panel(cx).update(cx, |panel, cx| {
            let shell = &panel.sessions[panel.active];
            shell.inject_pty_event_with_foreground(
                Event::Output(b"output of an unrelated foreground job\r\n".to_vec()),
                || Some(7102),
            );
            cx.notify();
        });
    });
    cx.run_until_parked();
    let offer_listed = offer_in_picker(cx);
    cx.simulate_keystrokes(window, "escape");
    assert_eq!(
        (has_terminal_selector(&f, OFFER_STRIP, cx), offer_listed),
        (true, true),
        "background inspector offer cleared by unrelated foreground output"
    );
}

#[gpui::test]
fn a_failed_attach_clears_its_offer(cx: &mut TestAppContext) {
    use crate::state::debug::DebugReply;
    use tempest_dap::{EndReason, SessionEvent};

    let f = Fixture::new(cx, true);
    for worker_setup_failed in [false, true] {
        synthetic_terminal(&f, &[INSPECTOR_BANNER, SECOND_INSPECTOR_BANNER], cx);
        assert!(has_terminal_selector(&f, OFFER_STRIP, cx));
        start_synthetic_attach(&f, 9333, cx);
        f.view(cx).update(cx, |view, cx| {
            if worker_setup_failed {
                view.debug_reply(DebugReply::StartFailed("adapter missing".into()), cx);
            } else {
                view.debug_inject(
                    SessionEvent::Ended {
                        reason: EndReason::StartFailed("connection refused".into()),
                    },
                    cx,
                );
            }
        });
        assert!(has_terminal_selector(&f, "terminal-grid", cx));
        assert!(!has_terminal_selector(&f, OFFER_STRIP, cx));
        f.click("terminal-tab-1", cx);
        assert!(has_terminal_selector(&f, OFFER_STRIP, cx));
    }
}

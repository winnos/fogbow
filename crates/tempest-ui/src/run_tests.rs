use crate::{
    actions,
    foundation::Foundation,
    grid::Grid,
    project_switch,
    state::{
        dock::ToolWindowId,
        runs::{Identity, RunId, State},
        settings::Settings,
        terminal::Paint,
        theme::Appearance,
    },
    theme_adapter::{ThemeAdapter, register_fonts},
};
use gpui::{AnyWindowHandle, Entity, TestAppContext, WindowHandle};
use gpui_component::Root;
use std::{
    fs, io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
use tempest_process::ExitStatus;
use tempest_run::Target;

pub(crate) const JOB: &str = r#"
    trap 'wait "$child"; exit 143' TERM
    /bin/sleep 60 &
    child=$!
    printf '%s\n' "$child" >> "$2.child"
    wait "$child"
"#;
pub(crate) const IGNORE_TERM: &str = r#"
    /bin/sleep 60 &
    child=$!
    trap '' TERM
    printf '%s\n' "$child" >> "$2.child"
    wait "$child"
    exec /bin/sleep 60
"#;

pub(crate) struct Fixture {
    _temp: tempfile::TempDir,
    pub project: PathBuf,
    pub(crate) next: PathBuf,
    bin: PathBuf,
    pub window: WindowHandle<Root>,
}

impl Fixture {
    pub(crate) fn new(cx: &mut TestAppContext, trusted: bool) -> Self {
        cx.executor().allow_parking();
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().canonicalize().unwrap();
        let project = path.join("project");
        let next = path.join("next");
        let support = path.join("support");
        let bin = path.join("bin");
        for dir in [&project, &next, &bin] {
            fs::create_dir(dir).unwrap();
        }
        fs::write(
            project.join("package.json"),
            r#"{"name":"example","scripts":{"build":"exit 0","test":"exit 0"}}"#,
        )
        .unwrap();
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
            view.update(cx, |view, _| {
                view.run_environment = Some(bin.clone().into())
            });
            window.activate_window();
            Root::new(view, window, cx)
        });
        cx.run_until_parked();
        Self {
            _temp: temp,
            project,
            next,
            bin,
            window,
        }
    }

    pub(crate) fn view(&self, cx: &mut TestAppContext) -> Entity<Foundation> {
        self.window.root(cx).unwrap().read_with(cx, |root, _| {
            root.view().clone().downcast::<Foundation>().unwrap()
        })
    }

    pub(crate) fn manager(&self, body: &str) {
        let path = self.bin.join("npm");
        fs::write(
            &path,
            format!("#!/bin/sh\nprintf '%s\\n' \"$$\" >> \"$2.leader\"\n{body}\n"),
        )
        .unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    pub(crate) fn start(&self, script: &str, cx: &mut TestAppContext) -> Option<RunId> {
        let target = Target::Script {
            package_dir: self.project.clone(),
            script: script.into(),
        };
        let view = self.view(cx);
        self.window
            .update(cx, |_, window, cx| {
                view.update(cx, |view, cx| {
                    view.start_run(Identity::from(&target), script, target, window, cx)
                })
            })
            .unwrap()
    }

    pub(crate) fn leaders(&self, script: &str) -> Vec<libc::pid_t> {
        pids(&self.project.join(format!("{script}.leader"))).collect()
    }

    pub(crate) fn wait_for_job(
        &self,
        script: &str,
        instance: usize,
        cx: &mut TestAppContext,
    ) -> Job {
        let mut job = None;
        wait(cx, |_| {
            let leader = self.leaders(script).get(instance).copied();
            let child = pids(&self.project.join(format!("{script}.child"))).nth(instance);
            job = leader
                .zip(child)
                .map(|(leader, child)| Job { leader, child });
            job.is_some()
        });
        let job = job.unwrap();
        assert!(alive(job.leader) && alive(job.child) && alive(-job.leader));
        job
    }

    pub(crate) fn state(&self, id: RunId, cx: &mut TestAppContext) -> State {
        self.view(cx)
            .read_with(cx, |view, _| view.runs.model.get(id).unwrap().state.clone())
    }

    pub(crate) fn grid(&self, id: RunId, cx: &mut TestAppContext) -> Arc<Grid> {
        self.view(cx)
            .read_with(cx, |view, _| view.runs.consoles[&id].grid.clone())
    }

    fn url(&self, id: RunId, cx: &mut TestAppContext) -> Option<String> {
        self.view(cx)
            .read_with(cx, |view, _| view.runs.model.get(id).unwrap().url.clone())
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        for name in ["build", "test", "dev"] {
            let leaders = self.leaders(name);
            let children = pids(&self.project.join(format!("{name}.child")));
            let live: Vec<_> = leaders
                .iter()
                .copied()
                .flat_map(|pid| [pid, -pid])
                .chain(children)
                .filter(|&pid| alive(pid))
                .collect();
            for &pid in &live {
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
            if !thread::panicking() {
                assert!(live.is_empty(), "fixture left live PIDs: {live:?}");
            }
        }
    }
}

fn pids(path: &Path) -> impl Iterator<Item = libc::pid_t> + use<> {
    let text = fs::read_to_string(path).unwrap_or_default();
    text.lines()
        .filter_map(|line| line.parse::<libc::pid_t>().ok())
        .filter(|&pid| pid > 1)
        .collect::<Vec<_>>()
        .into_iter()
}

fn alive(pid: libc::pid_t) -> bool {
    (unsafe { libc::kill(pid, 0) }) == 0
        || io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

pub(crate) struct Job {
    leader: libc::pid_t,
    child: libc::pid_t,
}

impl Job {
    pub(crate) fn stopped(&self) -> bool {
        !alive(self.leader) && !alive(self.child) && !alive(-self.leader)
    }

    pub(crate) fn assert_stopped(&self) {
        assert!(!alive(self.leader), "manager {} survived", self.leader);
        assert!(!alive(self.child), "child {} survived", self.child);
        assert!(
            !alive(-self.leader),
            "manager group {} survived",
            self.leader
        );
    }
}

pub(crate) fn wait(cx: &mut TestAppContext, mut ready: impl FnMut(&mut TestAppContext) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        cx.run_until_parked();
        if ready(cx) {
            return;
        }
        assert!(Instant::now() < deadline, "run did not settle");
        thread::sleep(Duration::from_millis(5));
    }
}

pub(crate) fn text(grid: &Grid) -> String {
    grid.emulator
        .lock()
        .snapshot()
        .rows
        .iter()
        .map(|row| row.iter().map(|cell| cell.text).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

#[gpui::test]
fn a_run_streams_output_into_its_tab_in_colour(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.manager(&format!(
        "printf '\\033[32mgreen\\033[0m\\n'; printf 'second\\n' >&2\n{JOB}"
    ));
    let id = f.start("build", cx).unwrap();
    let job = f.wait_for_job("build", 0, cx);
    let grid = f.grid(id, cx);
    wait(cx, |_| {
        text(&grid).contains("green") && text(&grid).contains("second")
    });
    let snapshot = grid.emulator.lock().snapshot();
    assert!(
        snapshot
            .rows
            .iter()
            .flatten()
            .any(|cell| cell.text == 'g' && cell.fg == Paint::Ansi(2))
    );
    f.view(cx).read_with(cx, |view, _| {
        assert!(view.dock.showing(ToolWindowId::Run));
        assert_eq!(view.runs.model.current().unwrap().id, id);
    });
    cx.quit();
    job.assert_stopped();
}

#[gpui::test]
fn force_color_is_set_for_the_child(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.manager(r#"printf 'FORCE_COLOR=%s' "$FORCE_COLOR""#);
    let id = f.start("test", cx).unwrap();
    wait(cx, |cx| {
        f.state(id, cx) == State::Exited(ExitStatus::Code(0))
    });
    assert!(text(&f.grid(id, cx)).contains("FORCE_COLOR=1"));
    assert_eq!(f.leaders("test").len(), 1);
}

#[gpui::test]
fn the_tab_shows_the_exit_code_when_the_script_ends(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.manager("exit 7");
    let id = f.start("test", cx).unwrap();
    wait(cx, |cx| {
        f.state(id, cx) == State::Exited(ExitStatus::Code(7))
    });
    assert_eq!(f.leaders("test").len(), 1);
}

#[gpui::test]
fn stopping_a_run_kills_the_script_and_its_descendant(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.manager(JOB);
    let id = f.start("build", cx).unwrap();
    let job = f.wait_for_job("build", 0, cx);
    f.view(cx).update(cx, |view, cx| view.stop_run(id, cx));
    wait(cx, |cx| matches!(f.state(id, cx), State::Exited(_)));
    job.assert_stopped();
}

#[gpui::test]
fn closing_a_running_tab_kills_it(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.manager(JOB);
    let id = f.start("build", cx).unwrap();
    let job = f.wait_for_job("build", 0, cx);
    f.view(cx).update(cx, |view, cx| view.close_run(id, cx));
    wait(cx, |_| job.stopped());
    job.assert_stopped();
    f.view(cx)
        .read_with(cx, |view, _| assert!(view.runs.model.current().is_none()));
}

#[gpui::test]
fn rerun_stops_the_old_instance_before_starting_and_clears_the_grid(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.manager(&format!(
        r#"
        if [ -f build.child ]; then
            read -r old < build.child
            if kill -0 "$old" 2>/dev/null; then
                printf overlap > overlap
            fi
            printf 'NEW\n'
        else
            printf 'OLD\n'
        fi
        {JOB}
    "#
    ));
    let id = f.start("build", cx).unwrap();
    let old = f.wait_for_job("build", 0, cx);
    let grid = f.grid(id, cx);
    wait(cx, |_| text(&grid).contains("OLD"));
    f.view(cx).update(cx, |view, cx| view.rerun(id, cx));
    let new = f.wait_for_job("build", 1, cx);
    wait(cx, |_| text(&grid).contains("NEW"));
    assert!(!text(&grid).contains("OLD"));
    assert!(!f.project.join("overlap").exists());
    old.assert_stopped();
    cx.quit();
    new.assert_stopped();
}

#[gpui::test]
fn switching_projects_kills_every_run(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.manager(IGNORE_TERM);
    f.start("build", cx).unwrap();
    let build = f.wait_for_job("build", 0, cx);
    f.start("test", cx).unwrap();
    let test = f.wait_for_job("test", 0, cx);
    let owner = f.view(cx);
    let attempt = f.project.join("package.json");
    let opened =
        crate::document_view::read_document(attempt.clone(), Some(f.project.clone())).unwrap();
    let key = opened.0.disk.key().clone();
    cx.update(|app| {
        app.dispatch_action(&project_switch::OpenRecentProject {
            path: f.next.clone(),
        })
    });
    let reopened = owner.update(cx, |view, cx| {
        assert!(view.project_switch_waiting);
        view.open_document(attempt, cx);
        view.activate_configured_navigation(&key, Some(opened));
        !view.documents.tabs.is_empty()
    });
    wait(cx, |cx| {
        f.view(cx)
            .read_with(cx, |view, _| view.project_root.as_ref() == Some(&f.next))
    });
    build.assert_stopped();
    test.assert_stopped();
    assert!(
        !reopened,
        "opening a document during project-switch wait created a tab"
    );
}

#[gpui::test]
fn quitting_kills_a_run_that_ignores_sigterm(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.manager(IGNORE_TERM);
    f.start("build", cx).unwrap();
    let job = f.wait_for_job("build", 0, cx);
    let start = Instant::now();
    cx.quit();
    job.assert_stopped();
    assert!((Duration::from_secs(2)..Duration::from_secs(6)).contains(&start.elapsed()));
}

#[gpui::test]
fn dropping_the_view_kills_live_runs(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.manager(JOB);
    f.start("build", cx).unwrap();
    let job = f.wait_for_job("build", 0, cx);
    AnyWindowHandle::from(f.window)
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    wait(cx, |_| job.stopped());
    job.assert_stopped();
}

#[gpui::test]
fn an_untrusted_project_cannot_start_a_run(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, false);
    f.manager("exit 0");
    assert!(f.start("build", cx).is_none());
    cx.run_until_parked();
    assert!(f.leaders("build").is_empty());
    f.view(cx)
        .read_with(cx, |view, _| assert!(view.runs.model.entries().is_empty()));
}

#[gpui::test]
fn a_missing_package_manager_shows_the_error_in_the_tab(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    let id = f.start("build", cx).unwrap();
    wait(cx, |cx| {
        f.state(id, cx) == State::Failed("Package manager Npm is not on PATH".into())
    });
    assert!(f.leaders("build").is_empty());
}

#[gpui::test]
fn stop_and_rerun_follow_the_current_run(cx: &mut TestAppContext) {
    use crate::state::actions::ActionId;

    let f = Fixture::new(cx, true);
    let enabled = |f: &Fixture, cx: &mut TestAppContext| {
        f.view(cx).read_with(cx, |view, _| {
            let context = view.action_context();
            [ActionId::Stop, ActionId::Rerun].map(|id| id.spec().enabled(&context, true))
        })
    };
    assert_eq!(enabled(&f, cx), [false, false]);
    f.manager(JOB);
    f.start("build", cx).unwrap();
    let build = f.wait_for_job("build", 0, cx);
    let test_id = f.start("test", cx).unwrap();
    let test = f.wait_for_job("test", 0, cx);
    assert_eq!(enabled(&f, cx), [true, true]);
    cx.simulate_keystrokes(f.window.into(), "cmd-f2");
    wait(cx, |cx| matches!(f.state(test_id, cx), State::Exited(_)));
    test.assert_stopped();
    assert!(!build.stopped());
    assert_eq!(enabled(&f, cx), [false, true]);
    cx.simulate_keystrokes(f.window.into(), "cmd-r");
    let restarted = f.wait_for_job("test", 1, cx);
    f.view(cx).read_with(cx, |view, _| {
        assert_eq!(view.runs.model.entries().len(), 2);
        assert_eq!(view.runs.model.current().unwrap().id, test_id);
    });
    cx.quit();
    restarted.assert_stopped();
    build.assert_stopped();
}

#[test]
fn a_url_is_not_assembled_from_two_streams() {
    use crate::{run::RunUrls, state::terminal::Stream};

    let mut urls = RunUrls::default();
    assert_eq!(urls.feed(Stream::Stdout, b"http://local"), None);
    assert_eq!(urls.feed(Stream::Stderr, b"host:1234/\n"), None);
    assert_eq!(
        urls.feed(Stream::Stdout, b"host:5173/\n").as_deref(),
        Some("http://localhost:5173/")
    );
    assert_eq!(urls.feed(Stream::Stderr, b"http://localhost:8080/\n"), None);
}

#[gpui::test]
fn a_detected_url_appears_in_the_run_header(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.manager(&format!(
        "printf '<i> [webpack-dev-server] Loopback: http://localhost:8080/, http://[::1]:8080/\\n' >&2\n{JOB}"
    ));
    let id = f.start("build", cx).unwrap();
    let job = f.wait_for_job("build", 0, cx);
    wait(cx, |cx| {
        f.url(id, cx).as_deref() == Some("http://localhost:8080/")
    });
    let mut visual = gpui::VisualTestContext::from_window(f.window.into(), cx);
    assert!(visual.debug_bounds("run-url").is_some());
    assert!(visual.debug_bounds("run-open-in-browser").is_some());
    f.window
        .update(cx, |_, window, cx| {
            assert!(window.is_action_available(&actions::OpenInBrowser, cx));
        })
        .unwrap();
    cx.quit();
    job.assert_stopped();
}

#[gpui::test]
fn rerun_clears_the_url_until_it_is_printed_again(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.manager(&format!("printf 'Local: http://localhost:5173/\\n'\n{JOB}"));
    let id = f.start("build", cx).unwrap();
    let first = f.wait_for_job("build", 0, cx);
    wait(cx, |cx| f.url(id, cx).is_some());
    f.manager(JOB);
    cx.simulate_keystrokes(f.window.into(), "cmd-r");
    assert_eq!(f.url(id, cx), None);
    let second = f.wait_for_job("build", 1, cx);
    first.assert_stopped();
    assert_eq!(f.url(id, cx), None);
    let mut visual = gpui::VisualTestContext::from_window(f.window.into(), cx);
    assert!(visual.debug_bounds("run-url").is_none());

    f.manager(&format!("printf 'Local: http://localhost:5174/\\n'\n{JOB}"));
    cx.simulate_keystrokes(f.window.into(), "cmd-r");
    let third = f.wait_for_job("build", 2, cx);
    second.assert_stopped();
    wait(cx, |cx| {
        f.url(id, cx).as_deref() == Some("http://localhost:5174/")
    });
    cx.quit();
    third.assert_stopped();
}

#[gpui::test]
fn open_in_browser_is_disabled_without_a_url(cx: &mut TestAppContext) {
    use crate::state::actions::ActionId;

    let f = Fixture::new(cx, true);
    let enabled = |cx: &mut TestAppContext| {
        f.view(cx).read_with(cx, |view, _| {
            ActionId::OpenInBrowser
                .spec()
                .enabled(&view.action_context(), true)
        })
    };
    assert!(!enabled(cx));
    f.manager(&format!(
        "printf 'http://localhost@evil.example/\\n'\n{JOB}"
    ));
    let id = f.start("build", cx).unwrap();
    let job = f.wait_for_job("build", 0, cx);
    let grid = f.grid(id, cx);
    wait(cx, |_| {
        text(&grid).contains("http://localhost@evil.example/")
    });
    assert!(!enabled(cx));
    assert!(
        gpui::VisualTestContext::from_window(f.window.into(), cx)
            .debug_bounds("run-open-in-browser")
            .is_none()
    );
    f.window
        .update(cx, |_, window, cx| {
            assert!(!window.is_action_available(&actions::OpenInBrowser, cx));
        })
        .unwrap();
    cx.quit();
    job.assert_stopped();
}

#[gpui::test]
fn the_dev_server_scene_draws_the_url_once_in_both_themes(cx: &mut TestAppContext) {
    use crate::state::scenes::Step;

    for appearance in [Appearance::Dark, Appearance::Light] {
        let f = Fixture::new(cx, true);
        cx.update(|app| app.set_global(ThemeAdapter::new(appearance)));
        let owner = f.view(cx);
        let arrange = |cx: &mut TestAppContext| {
            f.window
                .update(cx, |_, window, cx| {
                    owner.update(cx, |view, cx| {
                        assert!(view.arrange_run_scene(Step::RunDevServer, window, cx));
                        let run = view.runs.model.current().unwrap();
                        assert_eq!(run.url.as_deref(), Some("http://localhost:5173/"));
                        view.runs.consoles[&run.id].grid.clone()
                    })
                })
                .unwrap()
        };
        let grid = arrange(cx);
        assert!(Arc::ptr_eq(&grid, &arrange(cx)));
        assert_eq!(text(&grid).matches("VITE").count(), 1);
        let mut visual = gpui::VisualTestContext::from_window(f.window.into(), cx);
        assert!(visual.debug_bounds("run-url").is_some());
        assert!(visual.debug_bounds("run-open-in-browser").is_some());
        assert!(f.leaders("dev").is_empty());
    }
}

fn seed_browser_run(f: &Fixture, url: Option<&str>, cx: &mut TestAppContext) {
    let view = f.view(cx);
    f.window
        .update(cx, |_, window, cx| {
            view.update(cx, |view, cx| {
                assert!(view.arrange_run_scene(
                    crate::state::scenes::Step::RunDevServer,
                    window,
                    cx
                ));
                view.runs.scene = None;
                view.runs.model.get_mut(RunId(0)).unwrap().url = url.map(str::to_owned);
                view.debug.browser_paths =
                    Some([Some("/bin/sleep".into()), Some("/bin/sleep".into())]);
                cx.notify();
            });
        })
        .unwrap();
    cx.run_until_parked();
}

#[gpui::test]
fn debug_in_browser_is_available_only_with_a_url(cx: &mut TestAppContext) {
    use gpui::VisualTestContext;

    let f = Fixture::new(cx, true);
    for (url, available) in [(None, false), (Some("http://localhost:5173/"), true)] {
        seed_browser_run(&f, url, cx);
        let mut visual = VisualTestContext::from_window(f.window.into(), cx);
        assert_eq!(
            visual.debug_bounds("run-open-in-browser").is_some(),
            available
        );
        assert_eq!(
            visual.debug_bounds("run-debug-in-browser").is_some(),
            available
        );
        assert_eq!(
            f.window
                .update(cx, |_, window, cx| window
                    .is_action_available(&actions::DebugInBrowser, cx))
                .unwrap(),
            available
        );
    }
}

fn assert_debug_run_browser(
    f: &Fixture,
    cx: &mut TestAppContext,
    browser: tempest_dap::BrowserKind,
    url: &str,
) {
    use crate::state::debug::{BrowserLaunch, BrowserLaunchRequest, DebugCommand, LaunchKind};
    cx.run_until_parked();
    f.view(cx).read_with(cx, |view, _| {
        let [DebugCommand::Launch(request)] = view.debug_commands() else {
            panic!("expected one browser launch");
        };
        assert_eq!(
            request.target,
            LaunchKind::Browser(BrowserLaunch {
                browser,
                request: BrowserLaunchRequest::Launch {
                    url: Some(url.into())
                },
                web_root: f.project.clone(),
            })
        );
        assert!(view.debug.controller.live());
    });
}

#[gpui::test]
fn debug_in_browser_starts_a_chrome_session_on_the_run_url(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    let url = "http://localhost:5173/app";
    seed_browser_run(&f, Some(url), cx);
    let mut visual = gpui::VisualTestContext::from_window(f.window.into(), cx);
    let point = visual
        .debug_bounds("run-debug-in-browser")
        .unwrap()
        .center();
    visual.simulate_mouse_down(point, gpui::MouseButton::Left, gpui::Modifiers::default());
    visual.simulate_mouse_up(point, gpui::MouseButton::Left, gpui::Modifiers::default());
    assert_debug_run_browser(&f, cx, tempest_dap::BrowserKind::Chrome, url);
}

#[gpui::test]
fn a_wildcard_host_is_rewritten_before_debugging(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    seed_browser_run(&f, Some("http://0.0.0.0:8080/app?q=1"), cx);
    cx.dispatch_action(f.window.into(), actions::DebugInBrowser);
    assert_debug_run_browser(
        &f,
        cx,
        tempest_dap::BrowserKind::Chrome,
        "http://localhost:8080/app?q=1",
    );
}

#[gpui::test]
fn debug_in_browser_falls_back_to_edge_when_chrome_is_missing(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    let url = "http://localhost:5173/";
    seed_browser_run(&f, Some(url), cx);
    f.view(cx).update(cx, |view, _| {
        view.debug.browser_paths = Some([None, Some("/bin/sleep".into())]);
    });
    cx.dispatch_action(f.window.into(), actions::DebugInBrowser);
    assert_debug_run_browser(&f, cx, tempest_dap::BrowserKind::Edge, url);
}

#[gpui::test]
fn the_control_is_disabled_while_a_debug_session_is_live(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    let url = "http://localhost:5173/";
    seed_browser_run(&f, Some(url), cx);
    cx.dispatch_action(f.window.into(), actions::DebugInBrowser);
    assert_debug_run_browser(&f, cx, tempest_dap::BrowserKind::Chrome, url);
    let view = f.view(cx);
    f.window
        .update(cx, |_, window, cx| {
            view.update(cx, |view, cx| {
                view.show_tool_window(ToolWindowId::Run, window, cx)
            });
        })
        .unwrap();
    cx.run_until_parked();
    let mut visual = gpui::VisualTestContext::from_window(f.window.into(), cx);
    let point = visual
        .debug_bounds("run-debug-in-browser")
        .unwrap()
        .center();
    f.view(cx).read_with(cx, |view, _| {
        assert_eq!(
            view.tooltips
                .content_for("run-debug-in-browser")
                .unwrap()
                .lines(),
            ["A debug session is already active"]
        );
    });
    f.window
        .update(cx, |_, window, cx| {
            assert!(!window.is_action_available(&actions::DebugInBrowser, cx));
        })
        .unwrap();
    visual.simulate_mouse_down(point, gpui::MouseButton::Left, gpui::Modifiers::default());
    visual.simulate_mouse_up(point, gpui::MouseButton::Left, gpui::Modifiers::default());
    assert_debug_run_browser(&f, cx, tempest_dap::BrowserKind::Chrome, url);
}

#[gpui::test]
fn a_visible_running_header_refreshes_each_second(cx: &mut TestAppContext) {
    use std::{cell::Cell, rc::Rc};

    let f = Fixture::new(cx, true);
    f.manager(JOB);
    let id = f.start("build", cx).unwrap();
    let job = f.wait_for_job("build", 0, cx);
    wait(cx, |cx| f.state(id, cx) == State::Running);
    let redraw = |cx: &mut TestAppContext| {
        AnyWindowHandle::from(f.window)
            .update(cx, |_, window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
            })
            .unwrap();
        cx.run_until_parked();
    };
    redraw(cx);
    let updates = Rc::new(Cell::new(0));
    let view = f.view(cx);
    let _subscription = cx.update(|cx| {
        let count = updates.clone();
        cx.observe(&view, move |_, _| count.set(count.get() + 1))
    });
    cx.executor().advance_clock(Duration::from_millis(999));
    cx.run_until_parked();
    assert_eq!(updates.get(), 0);
    cx.executor().advance_clock(Duration::from_millis(1));
    cx.run_until_parked();
    assert_eq!(updates.get(), 1);
    f.view(cx).read_with(cx, |view, cx| {
        let run = view.runs.model.get(id).unwrap();
        assert_eq!(
            run.state.header(run.started, view.run_clock(cx)),
            "Running · 00:01"
        );
    });
    cx.simulate_keystrokes(f.window.into(), "shift-escape");
    redraw(cx);
    f.view(cx)
        .read_with(cx, |view, _| assert!(view.runs.header_timer.is_none()));
    cx.quit();
    job.assert_stopped();
}

mod selector {
    use super::*;
    use crate::state::{actions::ActionId, run_configs::Selection, scenes::Step};
    use gpui::{Modifiers, MouseButton, VisualTestContext};
    use tempest_run::{RunConfiguration, load_configurations, save_configurations};

    fn browser(f: &Fixture) -> RunConfiguration {
        RunConfiguration {
            name: "Web".into(),
            target: Target::JavaScriptDebug(Box::new(tempest_run::BrowserDebug {
                browser: tempest_run::Browser::Chrome,
                request: tempest_run::DebugRequest::Launch,
                url: Some("http://localhost:5173".into()),
                web_root: f.project.clone(),
                before_launch: None,
            })),
        }
    }

    #[gpui::test]
    fn run_on_a_javascript_debug_configuration_starts_no_run(cx: &mut TestAppContext) {
        let f = Fixture::new(cx, true);
        let view = f.view(cx);
        view.update(cx, |view, cx| {
            view.run_configs.saved = vec![browser(&f)];
            view.run_configs.selected = Some(Selection::Saved(0));
            view.recheck_run_selection();
            cx.notify();
        });
        cx.run_until_parked();
        f.window
            .update(cx, |_, window, cx| {
                view.update(cx, |view, cx| {
                    assert!(
                        ActionId::RunSelected
                            .spec()
                            .enabled(&view.action_context(), true)
                    );
                    view.run_selected(window, cx);
                    assert!(view.runs.model.entries().is_empty());
                })
            })
            .unwrap();
    }

    #[gpui::test]
    fn the_script_list_cannot_start_a_javascript_debug_target_as_a_run(cx: &mut TestAppContext) {
        let f = Fixture::new(cx, true);
        let view = f.view(cx);
        let entry = browser(&f);
        f.window
            .update(cx, |_, window, cx| {
                view.update(cx, |view, cx| {
                    view.run_configs.selected = None;
                    view.run_script_from_list(&entry.name, entry.target, window, cx);
                    assert!(view.runs.model.entries().is_empty());
                    assert!(view.run_configs.selected().is_none());
                })
            })
            .unwrap();
    }

    fn configure(f: &Fixture, entries: &[RunConfiguration], cx: &mut TestAppContext) {
        save_configurations(&f.project, entries).unwrap();
        f.view(cx).update(cx, |view, cx| {
            view.load_run_configurations(f.project.clone(), cx);
        });
        wait(cx, |cx| {
            f.view(cx)
                .read_with(cx, |view, _| view.run_config_load.is_none())
        });
    }

    fn script(f: &Fixture, name: &str, script: &str) -> RunConfiguration {
        RunConfiguration {
            name: name.into(),
            target: Target::Script {
                package_dir: f.project.clone(),
                script: script.into(),
            },
        }
    }

    fn click(f: &Fixture, selector: &'static str, cx: &mut TestAppContext) {
        let mut visual = VisualTestContext::from_window(f.window.into(), cx);
        let point = visual.debug_bounds(selector).expect(selector).center();
        visual.simulate_mouse_down(point, MouseButton::Left, Modifiers::default());
        visual.simulate_mouse_up(point, MouseButton::Left, Modifiers::default());
        visual.run_until_parked();
    }

    fn npm_build(f: &Fixture, cx: &mut TestAppContext) -> Job {
        f.manager(JOB);
        cx.dispatch_action(f.window.into(), actions::NpmScripts);
        wait(cx, |cx| {
            f.view(cx)
                .read_with(cx, |view, _| view.npm_scripts.model.rows.len() == 3)
        });
        cx.simulate_keystrokes(f.window.into(), "enter");
        f.wait_for_job("build", 0, cx)
    }

    #[gpui::test]
    fn the_selector_reads_add_configuration_when_there_are_none(cx: &mut TestAppContext) {
        let f = Fixture::new(cx, true);
        f.view(cx).read_with(cx, |view, _| {
            assert_eq!(view.run_selector_label(), "Add Configuration…")
        });
        click(&f, "toolbar-configurations", cx);
        f.view(cx).read_with(cx, |view, _| {
            let row = &view.menu.as_ref().unwrap().state.levels[0].rows[0];
            assert_eq!(row.title(), "Add Configuration…");
            assert_eq!(row.action, Some(ActionId::EditConfigurations));
        });
        cx.simulate_keystrokes(f.window.into(), "down enter");
        f.view(cx).read_with(cx, |view, _| {
            assert_eq!(view.run_dialog.as_ref().unwrap().model.entries.len(), 1);
        });
    }

    #[gpui::test]
    fn the_selector_shows_the_selected_name_and_truncates_a_long_one(cx: &mut TestAppContext) {
        let f = Fixture::new(cx, true);
        let name = "Chạy bản kiểm thử rất dài ".repeat(12);
        configure(
            &f,
            &[script(&f, "Build", "build"), script(&f, &name, "test")],
            cx,
        );
        click(&f, "toolbar-configurations", cx);
        cx.simulate_keystrokes(f.window.into(), "down enter");
        f.view(cx).read_with(cx, |view, _| {
            assert_eq!(view.run_selector_label(), name);
            assert!(view.menu.is_none());
        });
        let mut visual = VisualTestContext::from_window(f.window.into(), cx);
        let width = visual
            .debug_bounds("toolbar-configurations")
            .unwrap()
            .size
            .width;
        assert_eq!(f32::from(width), 240.);
    }

    #[gpui::test]
    fn control_option_r_opens_the_selector_menu(cx: &mut TestAppContext) {
        let f = Fixture::new(cx, true);
        configure(&f, &[script(&f, "Build", "build")], cx);
        cx.simulate_keystrokes(f.window.into(), "ctrl-alt-r");
        let mut visual = VisualTestContext::from_window(f.window.into(), cx);
        assert!(visual.debug_bounds("menu-panel-0").is_some());
        f.view(cx)
            .read_with(cx, |view, _| assert!(view.run_menu_target));
        cx.simulate_keystrokes(f.window.into(), "escape");
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        f.view(cx)
            .read_with(cx, |view, _| assert!(!view.run_menu_target));
    }

    #[gpui::test]
    fn a_long_selector_menu_scrolls_to_the_keyboard_highlight(cx: &mut TestAppContext) {
        let f = Fixture::new(cx, true);
        let entries: Vec<_> = (0..60)
            .map(|index| script(&f, &format!("Build {index}"), "build"))
            .collect();
        configure(&f, &entries, cx);
        cx.simulate_keystrokes(f.window.into(), "ctrl-alt-r up");
        f.view(cx).read_with(cx, |view, _| {
            let menu = view.menu.as_ref().unwrap();
            let level = &menu.state.levels[0];
            let selected = level.highlighted.unwrap();
            assert_eq!(
                level.rows[selected].action,
                Some(ActionId::EditConfigurations)
            );
            let scroll = menu.scroll.as_ref().unwrap();
            assert!(scroll.offset().y < crate::theme_adapter::length(0.));
            assert!(scroll.bottom_item() >= selected);
        });
    }

    #[gpui::test]
    fn shift_f10_runs_the_selected_configuration_into_its_tab(cx: &mut TestAppContext) {
        let f = Fixture::new(cx, true);
        f.manager(JOB);
        configure(&f, &[script(&f, "Build project", "build")], cx);
        cx.simulate_keystrokes(f.window.into(), "shift-f10");
        let job = f.wait_for_job("build", 0, cx);
        f.view(cx).read_with(cx, |view, _| {
            assert!(view.dock.showing(ToolWindowId::Run));
            let run = view.runs.model.current().unwrap();
            assert_eq!(run.identity, Identity::Saved("Build project".into()));
            assert_eq!(run.label, "Build project");
        });
        cx.quit();
        job.assert_stopped();
    }

    #[gpui::test]
    fn running_the_selected_command_and_quitting_leaves_no_child(cx: &mut TestAppContext) {
        let f = Fixture::new(cx, true);
        configure(
            &f,
            &[RunConfiguration {
                name: "Command".into(),
                target: Target::Command {
                    line: concat!(
                        "printf '%s\\n' \"$$\" >> build.leader; ",
                        "trap 'wait \"$child\"; exit 143' TERM; /bin/sleep 60 & child=$!; ",
                        "printf '%s\\n' \"$child\" >> build.child; wait \"$child\""
                    )
                    .into(),
                    cwd: f.project.clone(),
                },
            }],
            cx,
        );
        click(&f, "toolbar-run", cx);
        let job = f.wait_for_job("build", 0, cx);
        f.view(cx).read_with(cx, |view, _| {
            assert_eq!(
                view.runs.model.current().unwrap().identity,
                Identity::Saved("Command".into())
            );
        });
        cx.quit();
        job.assert_stopped();
    }

    #[gpui::test]
    fn pressing_run_while_running_reruns_in_the_same_tab(cx: &mut TestAppContext) {
        let f = Fixture::new(cx, true);
        f.manager(JOB);
        configure(&f, &[script(&f, "Build project", "build")], cx);
        click(&f, "toolbar-run", cx);
        let old = f.wait_for_job("build", 0, cx);
        let id = f
            .view(cx)
            .read_with(cx, |view, _| view.runs.model.current().unwrap().id);
        click(&f, "toolbar-run", cx);
        let new = f.wait_for_job("build", 1, cx);
        old.assert_stopped();
        f.view(cx).read_with(cx, |view, _| {
            assert_eq!(view.runs.model.entries().len(), 1);
            assert_eq!(view.runs.model.current().unwrap().id, id);
        });
        cx.quit();
        new.assert_stopped();
    }

    #[gpui::test]
    fn an_invalid_configuration_cannot_be_run(cx: &mut TestAppContext) {
        let f = Fixture::new(cx, true);
        f.manager("printf spawned > spawn.marker");
        configure(&f, &[script(&f, "Missing script", "missing")], cx);
        click(&f, "toolbar-run", cx);
        cx.simulate_keystrokes(f.window.into(), "shift-f10");
        f.view(cx).read_with(cx, |view, _| {
            assert!(!view.action_context().can_run_selected);
            assert_eq!(
                view.tooltips.content_for("toolbar-run").unwrap().lines(),
                ["Select a script from this package"]
            );
            assert!(view.runs.model.entries().is_empty());
        });
        assert!(!f.project.join("spawn.marker").exists());
    }

    #[gpui::test]
    fn run_is_disabled_with_a_reason_in_an_untrusted_folder(cx: &mut TestAppContext) {
        let f = Fixture::new(cx, false);
        f.manager("printf spawned > spawn.marker");
        f.view(cx)
            .update(cx, |view, cx| view.answer_folder_trust(false, cx));
        configure(&f, &[script(&f, "Build", "build")], cx);
        click(&f, "toolbar-run", cx);
        cx.simulate_keystrokes(f.window.into(), "shift-f10");
        click(&f, "toolbar-configurations", cx);
        f.view(cx).read_with(cx, |view, _| {
            let row = &view.menu.as_ref().unwrap().state.levels[0].rows[0];
            assert!(!row.enabled);
            assert_eq!(row.disabled_reason, Some(crate::npm_scripts::TRUST_NOTICE));
            for id in ["toolbar-run", "menu-0-0"] {
                assert_eq!(
                    view.tooltips.content_for(id).unwrap().lines(),
                    [crate::npm_scripts::TRUST_NOTICE]
                );
            }
            assert!(view.runs.model.entries().is_empty());
        });
        assert!(!f.project.join("spawn.marker").exists());
    }

    #[gpui::test]
    fn a_script_run_from_npm_scripts_becomes_a_temporary_entry(cx: &mut TestAppContext) {
        let f = Fixture::new(cx, true);
        let job = npm_build(&f, cx);
        click(&f, "toolbar-configurations", cx);
        f.view(cx).read_with(cx, |view, _| {
            let row = &view.menu.as_ref().unwrap().state.levels[0].rows[0];
            assert_eq!(row.title(), "build");
            assert_eq!(row.annotation, Some("Temporary"));
            assert_eq!(view.run_configs.selected, Some(Selection::Temporary(0)));
        });
        assert!(!f.project.join(tempest_run::CONFIG_PATH).exists());
        cx.quit();
        job.assert_stopped();
    }

    #[gpui::test]
    fn save_configuration_promotes_the_temporary_entry_and_writes_the_file(
        cx: &mut TestAppContext,
    ) {
        let f = Fixture::new(cx, true);
        let job = npm_build(&f, cx);
        let id = f
            .view(cx)
            .read_with(cx, |view, _| view.runs.model.current().unwrap().id);
        click(&f, "toolbar-configurations", cx);
        cx.simulate_keystrokes(f.window.into(), "down down enter");
        assert_eq!(
            load_configurations(&f.project).unwrap(),
            [script(&f, "build", "build")]
        );
        f.view(cx).read_with(cx, |view, _| {
            assert!(view.run_configs.temporary.is_empty());
            assert_eq!(view.run_configs.selected, Some(Selection::Saved(0)));
            let run = view.runs.model.current().unwrap();
            assert_eq!(run.id, id);
            assert_eq!(run.identity, Identity::Saved("build".into()));
        });
        cx.quit();
        job.assert_stopped();
    }

    #[gpui::test]
    fn malformed_run_json_disables_save_configuration_and_keeps_the_file(cx: &mut TestAppContext) {
        let f = Fixture::new(cx, true);
        let path = f.project.join(tempest_run::CONFIG_PATH);
        let malformed = b"{ malformed run configuration";
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, malformed).unwrap();
        f.view(cx).update(cx, |view, cx| {
            view.load_run_configurations(f.project.clone(), cx);
        });
        wait(cx, |cx| {
            f.view(cx)
                .read_with(cx, |view, _| view.run_config_load.is_none())
        });
        f.view(cx).update(cx, |view, cx| {
            assert!(view.run_configs.load_error.is_some());
            view.run_configs
                .record_script(script(&f, "build", "build").target);
            assert_eq!(view.run_configs.selected, Some(Selection::Temporary(0)));
            assert!(view.can_edit_configurations());
            view.toggle_run_menu(cx);
        });

        cx.run_until_parked();
        let save = f.view(cx).read_with(cx, |view, _| {
            let row = &view.menu.as_ref().unwrap().state.levels[0].rows[3];
            assert_eq!(row.action, Some(ActionId::SaveConfiguration));
            row.clone()
        });
        click(&f, "menu-row-0-3", cx);
        assert_eq!(fs::read(path).unwrap(), malformed);
        assert!(
            !save.enabled,
            "Save Configuration is enabled for malformed run.json"
        );
        assert_eq!(
            save.disabled_reason,
            Some("Fix .tempest/run.json and reopen Run Configurations.")
        );
    }

    #[gpui::test]
    fn the_selector_scene_arranges_once_in_both_themes(cx: &mut TestAppContext) {
        for appearance in [Appearance::Dark, Appearance::Light] {
            let f = Fixture::new(cx, true);
            cx.update(|app| app.set_global(ThemeAdapter::new(appearance)));
            cx.run_until_parked();
            let owner = f.view(cx);
            for _ in 0..2 {
                f.window
                    .update(cx, |_, window, cx| {
                        owner.update(cx, |view, cx| {
                            assert!(view.arrange_run_scene(Step::RunSelectorMenu, window, cx));
                            assert_eq!(view.run_configs.saved.len(), 1);
                            assert_eq!(view.run_configs.temporary.len(), 1);
                            assert!(view.runs.model.entries().is_empty());
                        })
                    })
                    .unwrap();
                cx.run_until_parked();
            }
            let mut visual = VisualTestContext::from_window(f.window.into(), cx);
            let saved = visual.debug_bounds("menu-row-title-0-0").unwrap();
            let row = visual.debug_bounds("menu-row-0-1").unwrap();
            let icon = visual.debug_bounds("menu-annotation-icon-0-1").unwrap();
            let name = visual.debug_bounds("menu-row-title-0-1").unwrap();
            let annotation = visual.debug_bounds("menu-annotation-0-1").unwrap();
            let (gap, padding) = visual.update(|_, cx| {
                let s = &cx.global::<ThemeAdapter>().scales;
                (
                    crate::theme_adapter::length(s.space.step_2),
                    crate::theme_adapter::length(s.metric.menu_row_padding_x),
                )
            });
            assert_eq!(icon.left(), saved.left(), "the circle leads the row");
            assert_eq!(
                name.left() - icon.right(),
                gap,
                "the name sits next to the circle"
            );
            assert_eq!(annotation.right(), row.right() - padding);
            assert!(name.right() <= annotation.left());
            assert!(!f.project.join(tempest_run::CONFIG_PATH).exists());
        }
    }
}

mod lifetime_and_trust {
    use super::*;
    use std::{cell::Cell, rc::Rc};
    use tempest_run::{RunConfiguration, save_configurations};

    fn revoke_trust_on_disk(f: &Fixture) {
        let support = f.project.parent().unwrap().join("support");
        fs::write(support.join("trust.json"), "[]\n").unwrap();
        assert!(!tempest_project::TrustStore::load(&support).is_trusted(&f.project));
    }

    #[gpui::test]
    fn stopping_a_run_that_ignores_sigterm_escalates_and_leaves_no_child(cx: &mut TestAppContext) {
        let f = Fixture::new(cx, true);
        f.manager(IGNORE_TERM);
        let id = f.start("build", cx).unwrap();
        let job = f.wait_for_job("build", 0, cx);
        let start = Instant::now();
        f.view(cx).update(cx, |view, cx| view.stop_run(id, cx));
        assert_eq!(f.state(id, cx), State::Stopping);
        wait(cx, |cx| matches!(f.state(id, cx), State::Exited(_)));
        job.assert_stopped();
        assert!(start.elapsed() >= Duration::from_millis(1500));
    }

    #[gpui::test]
    fn quitting_while_a_stop_is_still_escalating_leaves_no_child(cx: &mut TestAppContext) {
        let f = Fixture::new(cx, true);
        f.manager(IGNORE_TERM);
        let id = f.start("build", cx).unwrap();
        let job = f.wait_for_job("build", 0, cx);
        f.view(cx).update(cx, |view, cx| view.stop_run(id, cx));
        assert_eq!(f.state(id, cx), State::Stopping);
        cx.quit();
        job.assert_stopped();
    }

    #[gpui::test]
    fn closing_a_tab_whose_run_ignores_sigterm_leaves_no_child(cx: &mut TestAppContext) {
        let f = Fixture::new(cx, true);
        f.manager(IGNORE_TERM);
        let id = f.start("build", cx).unwrap();
        let job = f.wait_for_job("build", 0, cx);
        f.view(cx).update(cx, |view, cx| view.close_run(id, cx));
        f.view(cx).read_with(cx, |view, _| {
            assert!(view.runs.model.entries().is_empty());
            assert!(view.runs.consoles.is_empty());
        });
        wait(cx, |_| job.stopped());
        job.assert_stopped();
    }

    #[gpui::test]
    fn rerun_of_a_run_that_ignores_sigterm_starts_only_after_the_old_group_is_gone(
        cx: &mut TestAppContext,
    ) {
        let f = Fixture::new(cx, true);
        f.manager(&format!(
            r#"
            read -r first < build.leader
            if [ "$first" != "$$" ] && kill -0 "$first" 2>/dev/null; then
                printf overlap > overlap
            fi
            {IGNORE_TERM}
        "#
        ));
        let id = f.start("build", cx).unwrap();
        let old = f.wait_for_job("build", 0, cx);
        f.view(cx).update(cx, |view, cx| view.rerun(id, cx));
        let new = f.wait_for_job("build", 1, cx);
        old.assert_stopped();
        assert!(
            !f.project.join("overlap").exists(),
            "the new run overlapped the old group"
        );
        f.view(cx)
            .read_with(cx, |view, _| assert_eq!(view.runs.model.entries().len(), 1));
        cx.quit();
        new.assert_stopped();
    }

    #[gpui::test]
    fn a_run_is_refused_when_trust_was_revoked_on_disk_after_the_window_trusted_it(
        cx: &mut TestAppContext,
    ) {
        let f = Fixture::new(cx, true);
        f.manager("exit 0");
        let id = f.start("build", cx).unwrap();
        wait(cx, |cx| {
            f.state(id, cx) == State::Exited(ExitStatus::Code(0))
        });
        assert_eq!(f.leaders("build").len(), 1);
        revoke_trust_on_disk(&f);
        f.view(cx).update(cx, |view, cx| view.rerun(id, cx));
        wait(cx, |cx| matches!(f.state(id, cx), State::Failed(_)));
        assert_eq!(
            f.leaders("build").len(),
            1,
            "a script ran in an untrusted folder"
        );
        let command = f.project.join("command.marker");
        let target = Target::Command {
            line: format!("printf ran > '{}'", command.display()),
            cwd: f.project.clone(),
        };
        let view = f.view(cx);
        let id = f
            .window
            .update(cx, |_, window, cx| {
                view.update(cx, |view, cx| {
                    view.start_run(Identity::from(&target), "command", target, window, cx)
                })
            })
            .unwrap()
            .unwrap();
        wait(cx, |cx| matches!(f.state(id, cx), State::Failed(_)));
        assert!(!command.exists(), "a command ran in an untrusted folder");
    }

    #[gpui::test]
    fn a_configured_command_whose_cwd_symlink_leaves_the_project_spawns_nothing(
        cx: &mut TestAppContext,
    ) {
        let f = Fixture::new(cx, true);
        let outside = f.project.parent().unwrap().join("outside");
        fs::create_dir(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, f.project.join("escape")).unwrap();
        save_configurations(
            &f.project,
            &[RunConfiguration {
                name: "Escape".into(),
                target: Target::Command {
                    line: "printf ran > ran.marker".into(),
                    cwd: f.project.join("escape"),
                },
            }],
        )
        .unwrap();
        f.view(cx).update(cx, |view, cx| {
            view.load_run_configurations(f.project.clone(), cx);
        });
        wait(cx, |cx| {
            f.view(cx)
                .read_with(cx, |view, _| view.run_config_load.is_none())
        });
        cx.simulate_keystrokes(f.window.into(), "shift-f10");
        cx.run_until_parked();
        thread::sleep(Duration::from_millis(200));
        cx.run_until_parked();
        f.view(cx).read_with(cx, |view, _| {
            assert_eq!(
                view.run_config_error,
                Some(crate::state::run_configs::Invalid::WorkingDirectory)
            );
            assert!(!view.action_context().can_run_selected);
            assert!(view.runs.model.entries().is_empty());
        });
        assert!(
            !outside.join("ran.marker").exists(),
            "the command ran outside the project"
        );
        assert!(!f.project.join("escape/ran.marker").exists());
    }

    #[gpui::test]
    fn open_in_browser_opens_a_zero_address_as_localhost(cx: &mut TestAppContext) {
        let f = Fixture::new(cx, true);
        f.manager(&format!(
            "printf '  Local:   http://0.0.0.0:5173/\\n'\n{JOB}"
        ));
        let id = f.start("build", cx).unwrap();
        let job = f.wait_for_job("build", 0, cx);
        wait(cx, |cx| {
            f.url(id, cx).as_deref() == Some("http://0.0.0.0:5173/")
        });
        assert_eq!(cx.opened_url(), None);
        cx.dispatch_action(f.window.into(), actions::OpenInBrowser);
        assert_eq!(cx.opened_url().as_deref(), Some("http://localhost:5173/"));
        cx.quit();
        job.assert_stopped();
    }

    #[gpui::test]
    fn a_large_run_stream_completes_with_capped_scrollback_and_coalesced_redraws(
        cx: &mut TestAppContext,
    ) {
        let f = Fixture::new(cx, true);
        f.manager("/usr/bin/yes | /usr/bin/head -c 4194304");
        let view = f.view(cx);
        let notifies = Rc::new(Cell::new(0usize));
        let _subscription = cx.update(|cx| {
            let count = notifies.clone();
            cx.observe(&view, move |_, _| count.set(count.get() + 1))
        });
        let id = f.start("test", cx).unwrap();
        // Let the whole stream drain without driving the foreground, so no frame
        // is painted and every wake after the first must be coalesced.
        let deadline = Instant::now() + Duration::from_secs(120);
        let mut leader = None;
        while leader.is_none_or(alive) {
            assert!(Instant::now() < deadline, "the 4 MiB run did not finish");
            leader = leader.or_else(|| f.leaders("test").first().copied());
            thread::sleep(Duration::from_millis(5));
        }
        thread::sleep(Duration::from_millis(500));
        let before = notifies.get();
        wait(cx, |cx| {
            f.state(id, cx) == State::Exited(ExitStatus::Code(0))
        });
        let during = notifies.get() - before;
        let grid = f.grid(id, cx);
        assert_eq!(
            grid.emulator.lock().history_len(),
            crate::state::terminal::SCROLLBACK_LINES
        );
        assert!(text(&grid).contains('y'));
        // 4 MiB arrive in at least 64 batches of 64 KiB. With no paint in between,
        // the drain requests one wake, so the view sees a handful of updates.
        assert!(
            during <= 8,
            "{during} view updates for one unpainted stream"
        );
    }
}

#[gpui::test]
fn header_stop_stops_the_selected_configuration_not_the_active_tab(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.manager(JOB);
    let selected = f.start("build", cx).unwrap();
    let build = f.wait_for_job("build", 0, cx);
    let active = f.start("test", cx).unwrap();
    let test = f.wait_for_job("test", 0, cx);
    select_build_for_toolbar(&f, cx);
    assert_eq!(
        f.view(cx)
            .read_with(cx, |view, _| view.runs.model.current().unwrap().id),
        active
    );
    let mut visual = gpui::VisualTestContext::from_window(f.window.into(), cx);
    visual.run_until_parked();
    assert_eq!(
        f.view(cx).read_with(cx, |view, _| view
            .tooltips
            .content_for("toolbar-run")
            .unwrap()
            .lines()),
        ["Rerun build"]
    );
    click_toolbar_run_control(&mut visual, "toolbar-stop");
    wait(cx, |cx| matches!(f.state(selected, cx), State::Exited(_)));
    build.assert_stopped();
    assert!(!test.stopped());
    visual.run_until_parked();
    assert!(visual.debug_bounds("toolbar-stop").is_none());
    assert!(visual.debug_bounds("toolbar-run").is_some());
    assert_eq!(
        f.view(cx).read_with(cx, |view, _| view
            .tooltips
            .content_for("toolbar-run")
            .unwrap()
            .lines()),
        ["Run Configuration (⇧F10)"]
    );
    cx.quit();
    test.assert_stopped();
}

#[gpui::test]
fn header_rerun_restarts_the_selected_configuration(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.manager(JOB);
    f.start("build", cx).unwrap();
    let build = f.wait_for_job("build", 0, cx);
    f.start("test", cx).unwrap();
    let test = f.wait_for_job("test", 0, cx);
    select_build_for_toolbar(&f, cx);
    let mut visual = gpui::VisualTestContext::from_window(f.window.into(), cx);
    click_toolbar_run_control(&mut visual, "toolbar-run");
    let restarted = f.wait_for_job("build", 1, cx);
    build.assert_stopped();
    assert!(!test.stopped());
    assert_eq!(f.leaders("test").len(), 1);
    cx.quit();
    test.assert_stopped();
    restarted.assert_stopped();
}

fn select_build_for_toolbar(f: &Fixture, cx: &mut TestAppContext) {
    f.view(cx).update(cx, |view, cx| {
        view.run_configs.record_script(Target::Script {
            package_dir: f.project.clone(),
            script: "build".into(),
        });
        view.recheck_run_selection();
        cx.notify();
    });
}

fn click_toolbar_run_control(visual: &mut gpui::VisualTestContext, target: &'static str) {
    visual.run_until_parked();
    let bounds = visual.debug_bounds(target).expect(target);
    visual.simulate_mouse_down(
        bounds.center(),
        gpui::MouseButton::Left,
        gpui::Modifiers::default(),
    );
    visual.simulate_mouse_up(
        bounds.center(),
        gpui::MouseButton::Left,
        gpui::Modifiers::default(),
    );
    visual.run_until_parked();
}

#[gpui::test]
fn header_rerun_uses_the_edited_saved_configuration_target(cx: &mut TestAppContext) {
    use crate::state::run_configs::Selection;
    use tempest_run::RunConfiguration;

    let f = Fixture::new(cx, true);
    f.manager(JOB);
    let view = f.view(cx);
    let script = |name: &str| Target::Script {
        package_dir: f.project.clone(),
        script: name.into(),
    };
    view.update(cx, |view, cx| {
        view.run_configs.saved = vec![RunConfiguration {
            name: "Task".into(),
            target: script("build"),
        }];
        view.run_configs.selected = Some(Selection::Saved(0));
        view.recheck_run_selection();
        cx.notify();
    });
    let mut visual = gpui::VisualTestContext::from_window(f.window.into(), cx);
    visual.run_until_parked();
    visual.dispatch_action(actions::RunSelected);
    let original = f.wait_for_job("build", 0, cx);
    view.update(cx, |view, cx| {
        view.run_configs.saved[0].target = script("test");
        view.recheck_run_selection();
        cx.notify();
    });
    click_toolbar_run_control(&mut visual, "toolbar-run");
    view.read_with(cx, |view, _| {
        assert_eq!(
            view.runs.model.get(RunId(0)).unwrap().target,
            script("test")
        );
    });
    let restarted = f.wait_for_job("test", 0, cx);
    original.assert_stopped();
    assert_eq!(f.leaders("build").len(), 1);
    cx.quit();
    restarted.assert_stopped();
}

#[gpui::test]
fn debug_in_browser_without_any_browser_starts_chrome_to_report_it_missing(
    cx: &mut TestAppContext,
) {
    // The launch then fails with the Chrome "not found, checked: …" message.
    let f = Fixture::new(cx, true);
    let url = "http://localhost:5173/";
    seed_browser_run(&f, Some(url), cx);
    f.view(cx).update(cx, |view, _| {
        view.debug.browser_paths = Some([None, None]);
    });
    cx.dispatch_action(f.window.into(), actions::DebugInBrowser);
    assert_debug_run_browser(&f, cx, tempest_dap::BrowserKind::Chrome, url);
}

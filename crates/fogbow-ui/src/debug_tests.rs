use crate::{
    debug::{Payload, Update},
    foundation::Foundation,
    run_tests::Fixture,
    state::{
        actions::ActionId,
        debug::{DebugAction, DebugCommand, DebugReply, LaunchKind, Phase},
        run_configs::Selection,
    },
};
use fogbow_dap::{BrowserKind, EndReason, JS_DEBUG_ENV, SessionEvent, SessionId};
use fogbow_run::{Browser, BrowserDebug, DebugRequest, RunConfiguration, Target};
use futures::FutureExt;
use gpui::{TestAppContext, VisualTestContext};
use std::{ffi::OsStr, fs, sync::Mutex, time::Duration};

const DEBUGGEE: &str = include_str!("../../../fixtures/node-debuggee/app.js");
const WORKER_TIMEOUT: Duration = Duration::from_secs(30);
static NODE_DEBUGGEE_SLOT: Mutex<()> = Mutex::new(());

pub(crate) fn node_fixture(cx: &mut TestAppContext, trusted: bool) -> Fixture {
    let fixture = Fixture::new(cx, trusted);
    fs::write(fixture.project.join("app.js"), DEBUGGEE).unwrap();
    let target = Target::Command {
        cwd: fixture.project.clone(),
        line: r#"node app.js "two words" --flag"#.into(),
    };
    let view = fixture.view(cx);
    view.update(cx, |view, cx| {
        if !trusted {
            view.answer_folder_trust(false, cx);
        }
        view.open_document(fixture.project.join("app.js"), cx);
        view.run_configs.saved = vec![RunConfiguration {
            name: "Example Node".into(),
            target,
        }];
        view.run_configs.selected = Some(Selection::Saved(0));
        view.recheck_run_selection();
        cx.notify();
    });
    cx.run_until_parked();
    fixture
}

pub(crate) fn launch(fixture: &Fixture, cx: &mut TestAppContext) {
    cx.run_until_parked();
    cx.simulate_keystrokes(fixture.window.into(), "shift-f9");
    cx.run_until_parked();
}

pub(super) fn select_browser(fixture: &Fixture, cx: &mut TestAppContext, browser: BrowserDebug) {
    fixture.view(cx).update(cx, |view, cx| {
        view.run_configs.saved[0] = RunConfiguration {
            name: "Example browser".into(),
            target: Target::JavaScriptDebug(Box::new(browser)),
        };
        view.recheck_run_selection();
        cx.notify();
    });
    cx.run_until_parked();
}

pub(super) fn browser_config(fixture: &Fixture) -> BrowserDebug {
    BrowserDebug {
        browser: Browser::Chrome,
        request: DebugRequest::Launch,
        url: Some("http://localhost:5173/app".into()),
        web_root: fixture.project.clone(),
        before_launch: None,
    }
}

#[gpui::test]
fn a_javascript_debug_configuration_builds_a_browser_launch(cx: &mut TestAppContext) {
    use crate::state::debug::{BrowserLaunch, BrowserLaunchRequest};

    let fixture = node_fixture(cx, true);
    let mut config = browser_config(&fixture);
    config.browser = Browser::Edge;
    config.request = DebugRequest::Attach { port: 9333 };
    config.web_root = fixture.project.join("web");
    select_browser(&fixture, cx, config.clone());
    launch(&fixture, cx);
    fixture.view(cx).read_with(cx, |view, _| {
        let [DebugCommand::Launch(request)] = view.debug_commands() else {
            panic!("expected one browser attach");
        };
        assert_eq!(request.name, "Edge — attach :9333");
        assert_eq!(
            view.debug
                .controller
                .state
                .session(SessionId::ROOT)
                .unwrap()
                .name,
            request.name,
        );
        assert_eq!(
            request.target,
            LaunchKind::Browser(BrowserLaunch {
                browser: BrowserKind::Edge,
                request: BrowserLaunchRequest::Attach {
                    port: 9333,
                    url: config.url
                },
                web_root: config.web_root,
            })
        );
    });
}

#[gpui::test]
fn run_and_debug_both_start_a_browser_session(cx: &mut TestAppContext) {
    for run in [true, false] {
        let fixture = node_fixture(cx, true);
        select_browser(&fixture, cx, browser_config(&fixture));
        if run {
            cx.dispatch_action(fixture.window.into(), crate::actions::RunSelected);
            cx.run_until_parked();
        } else {
            launch(&fixture, cx);
        }
        fixture.view(cx).read_with(cx, |view, _| {
            let [DebugCommand::Launch(request)] = view.debug_commands() else {
                panic!("expected one browser launch, Run action: {run}");
            };
            assert!(matches!(request.target, LaunchKind::Browser(_)));
            assert_eq!(request.name, "Chrome — localhost:5173");
            assert!(view.runs.model.entries().is_empty());
            assert_eq!(view.debug.controller.phase, Phase::Starting);
        });
    }
}

#[gpui::test]
fn a_missing_browser_shows_the_checked_paths(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    select_browser(&fixture, cx, browser_config(&fixture));
    fixture.view(cx).update(cx, |view, _| {
        view.debug.spawn_worker = true;
        view.debug.adapter_env = Some(fixture.project.join("missing-adapter").into());
        view.debug.browser_paths = Some([None, None]);
    });
    launch(&fixture, cx);
    let view = fixture.view(cx);
    Foundation::debug_wait_for(
        &view,
        cx,
        |debug| debug.phase == Phase::Idle,
        WORKER_TIMEOUT,
    );
    view.read_with(cx, |view, _| {
        let message = view.debug.controller.failure.as_deref().unwrap();
        assert!(
            message.starts_with("Google Chrome was not found. Checked: "),
            "{message}"
        );
        for path in
            fogbow_dap::browser_candidates(BrowserKind::Chrome, &std::env::home_dir().unwrap())
        {
            assert!(message.contains(path.to_str().unwrap()), "{message}");
        }
    });
}

fn before_launch_fixture(cx: &mut TestAppContext) -> Fixture {
    let fixture = node_fixture(cx, true);
    let mut config = browser_config(&fixture);
    config.url = None;
    config.before_launch = Some("dev".into());
    let path = std::ffi::CString::new(fixture.project.join("hold").as_os_str().as_encoded_bytes())
        .unwrap();
    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
    fixture.view(cx).update(cx, |view, _| {
        view.run_configs.saved.push(RunConfiguration {
            name: "dev".into(),
            target: Target::Command {
                line: "exec /bin/cat hold".into(),
                cwd: fixture.project.clone(),
            },
        });
    });
    select_browser(&fixture, cx, config);
    fixture
}

fn seed_dev_server(
    fixture: &Fixture,
    cx: &mut TestAppContext,
    url: Option<&str>,
) -> crate::state::runs::RunId {
    use crate::state::runs::{Identity, State};
    fixture.view(cx).update(cx, |view, cx| {
        let id = view
            .runs
            .model
            .start(
                Identity::Saved("dev".into()),
                "dev",
                view.run_configs.saved[1].target.clone(),
                cx.background_executor().now(),
            )
            .unwrap();
        let run = view.runs.model.get_mut(id).unwrap();
        run.url = url.map(str::to_owned);
        run.state = State::Running;
        id
    })
}

fn launched_url(fixture: &Fixture, cx: &mut TestAppContext) -> Option<String> {
    use crate::state::debug::BrowserLaunchRequest;
    fixture.view(cx).read_with(cx, |view, _| {
        let [DebugCommand::Launch(request)] = view.debug_commands() else {
            panic!(
                "expected one browser launch, got {:?}",
                view.debug_commands()
            );
        };
        let LaunchKind::Browser(browser) = &request.target else {
            panic!("expected a browser request");
        };
        let BrowserLaunchRequest::Launch { url } = &browser.request else {
            panic!("expected a browser launch");
        };
        url.clone()
    })
}

#[gpui::test]
fn before_launch_reuses_a_live_run_with_a_url(cx: &mut TestAppContext) {
    let fixture = before_launch_fixture(cx);
    let url = "http://localhost:5173/page";
    let id = seed_dev_server(&fixture, cx, Some(url));
    launch(&fixture, cx);
    assert_eq!(launched_url(&fixture, cx).as_deref(), Some(url));
    fixture.view(cx).read_with(cx, |view, _| {
        let [run] = view.runs.model.entries() else {
            panic!("expected the original run");
        };
        assert_eq!(run.id, id);
        assert_eq!(run.url.as_deref(), Some(url));
        assert_eq!(run.state, crate::state::runs::State::Running);
    });
}

#[gpui::test]
fn before_launch_waits_for_a_live_run_without_a_url(cx: &mut TestAppContext) {
    let fixture = before_launch_fixture(cx);
    let id = seed_dev_server(&fixture, cx, None);
    launch(&fixture, cx);
    let view = fixture.view(cx);
    view.read_with(cx, |view, _| {
        assert_eq!(view.debug.controller.phase, Phase::WaitingForDevServer);
        assert!(view.debug_commands().is_empty());
        assert_eq!(
            view.debug.before_launch_status().as_deref(),
            Some("Waiting for 'dev' to print a URL…")
        );
    });
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    assert!(visual.debug_bounds("debug-before-launch-status").is_some());
    let url = "http://localhost:5173/";
    view.update(cx, |view, cx| view.inject_run_url(id, url.into(), cx));
    assert_eq!(launched_url(&fixture, cx).as_deref(), Some(url));
}

#[gpui::test]
fn before_launch_starts_the_dependency_when_none_is_live(cx: &mut TestAppContext) {
    use crate::state::runs::Identity;

    let fixture = before_launch_fixture(cx);
    launch(&fixture, cx);
    let view = fixture.view(cx);
    let id = view.read_with(cx, |view, _| {
        let [run] = view.runs.model.entries() else {
            panic!("expected one dependency run");
        };
        assert_eq!(run.identity, Identity::Saved("dev".into()));
        assert_eq!(run.target, view.run_configs.saved[1].target);
        assert!(run.state.can_stop());
        assert!(view.runs.consoles.contains_key(&run.id));
        assert_eq!(view.debug.controller.phase, Phase::WaitingForDevServer);
        run.id
    });
    let url = "http://localhost:5173/";
    view.update(cx, |view, cx| view.inject_run_url(id, url.into(), cx));
    assert_eq!(launched_url(&fixture, cx).as_deref(), Some(url));
    cx.quit();
}

#[gpui::test]
fn stop_debugging_cancels_the_wait_and_leaves_the_dev_server_running(cx: &mut TestAppContext) {
    let fixture = before_launch_fixture(cx);
    let id = seed_dev_server(&fixture, cx, None);
    launch(&fixture, cx);
    cx.dispatch_action(fixture.window.into(), crate::actions::DebugStop);
    fixture.view(cx).update(cx, |view, cx| {
        assert_eq!(view.debug.controller.phase, Phase::Idle);
        assert!(view.debug.before_launch_status().is_none());
        assert_eq!(
            view.runs.model.get(id).unwrap().state,
            crate::state::runs::State::Running
        );
        view.inject_run_url(id, "http://localhost:5173/".into(), cx);
        assert!(view.debug_commands().is_empty());
        assert_eq!(view.debug.controller.phase, Phase::Idle);
    });
}

#[gpui::test]
fn ending_the_debug_session_keeps_the_dev_server(cx: &mut TestAppContext) {
    let fixture = before_launch_fixture(cx);
    let url = "http://localhost:5173/";
    let id = seed_dev_server(&fixture, cx, Some(url));
    launch(&fixture, cx);
    assert_eq!(launched_url(&fixture, cx).as_deref(), Some(url));
    fixture.view(cx).update(cx, |view, cx| {
        view.debug_inject(
            SessionEvent::Ended {
                reason: EndReason::Terminated,
            },
            cx,
        );
        assert_eq!(view.debug.controller.phase, Phase::Idle);
        assert_eq!(
            view.runs.model.get(id).unwrap().state,
            crate::state::runs::State::Running
        );
    });
}

#[gpui::test]
fn before_launch_expires_on_the_debug_timer(cx: &mut TestAppContext) {
    let fixture = before_launch_fixture(cx);
    let id = seed_dev_server(&fixture, cx, None);
    launch(&fixture, cx);
    cx.executor()
        .advance_clock(crate::state::browser_debug::URL_WAIT);
    cx.run_until_parked();
    fixture.view(cx).read_with(cx, |view, _| {
        assert_eq!(view.debug.controller.phase, Phase::Idle);
        assert_eq!(
            view.debug.controller.failure.as_deref(),
            Some("'dev' printed no URL within 60 s")
        );
        assert!(view.debug_commands().is_empty());
        assert_eq!(
            view.runs.model.get(id).unwrap().state,
            crate::state::runs::State::Running
        );
    });
}

#[gpui::test]
fn shift_f9_launches_the_selected_node_command(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    launch(&fixture, cx);
    fixture.view(cx).read_with(cx, |view, _| {
        let [DebugCommand::Launch(request)] = view.debug_commands() else {
            panic!("expected one launch, got {:?}", view.debug_commands());
        };
        assert_eq!(request.name, "Example Node");
        assert_eq!(
            request.target,
            LaunchKind::Program(fixture.project.join("app.js"))
        );
        assert_eq!(request.cwd, fixture.project);
        assert_eq!(request.args, ["two words", "--flag"]);
        assert_eq!(view.debug.controller.phase, Phase::Starting);
    });
}

#[gpui::test]
fn the_launch_carries_enabled_breakpoints_only(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let view = fixture.view(cx);
    view.update(cx, |view, cx| {
        view.toggle_breakpoint_at(1, cx);
        view.toggle_breakpoint_at(3, cx);
        view.toggle_breakpoint_enabled_at(3, cx);
    });
    launch(&fixture, cx);
    view.read_with(cx, |view, _| {
        let [DebugCommand::Launch(request)] = view.debug_commands() else {
            panic!("expected one launch, got {:?}", view.debug_commands());
        };
        assert_eq!(
            request.breakpoints,
            [(
                fixture.project.join("app.js"),
                vec![fogbow_dap::protocol::SourceBreakpoint::line(2)]
            )]
        );
    });
}

#[gpui::test]
fn a_script_configuration_launches_the_package_manager_runtime(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let view = fixture.view(cx);
    view.update(cx, |view, cx| {
        view.run_configs.saved[0].target = Target::Script {
            package_dir: fixture.project.clone(),
            script: "build".into(),
        };
        view.recheck_run_selection();
        cx.notify();
    });
    launch(&fixture, cx);
    view.read_with(cx, |view, _| {
        let [DebugCommand::Launch(request)] = view.debug_commands() else {
            panic!("expected one launch, got {:?}", view.debug_commands());
        };
        assert_eq!(request.cwd, fixture.project);
        assert_eq!(
            request.target,
            LaunchKind::Runtime {
                executable: "npm",
                args: vec!["run".into(), "build".into()],
            }
        );
        assert!(request.args.is_empty());
    });
}

#[gpui::test]
fn a_command_that_is_not_node_keeps_debug_disabled_with_a_reason(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let view = fixture.view(cx);
    view.update(cx, |view, cx| {
        view.run_configs.saved[0].target = Target::Command {
            cwd: fixture.project.clone(),
            line: "echo hello".into(),
        };
        view.recheck_run_selection();
        cx.notify();
    });
    launch(&fixture, cx);
    view.read_with(cx, |view, _| {
        assert!(!view.can_debug_selected());
        assert_eq!(
            view.tooltips.content_for("toolbar-debug").unwrap().lines(),
            ["Debug requires a command of the form node <program> [args]"]
        );
        assert!(view.debug_commands().is_empty());
    });
}

#[gpui::test]
fn an_untrusted_folder_cannot_start_a_debug_session(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, false);
    launch(&fixture, cx);
    fixture.view(cx).read_with(cx, |view, _| {
        assert_eq!(view.server_trust(), Some(false));
        assert!(!view.can_debug_selected());
        assert_eq!(
            view.debug_disabled_reason(),
            Some(crate::npm_scripts::TRUST_NOTICE)
        );
        assert!(view.debug_commands().is_empty());
    });
}

#[gpui::test]
fn a_missing_adapter_reports_where_it_looked(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let view = fixture.view(cx);
    let missing = fixture.project.join("missing-adapter");
    view.update(cx, |view, _| {
        view.debug.spawn_worker = true;
        view.debug.adapter_env = Some(missing.clone().into());
    });
    launch(&fixture, cx);
    Foundation::debug_wait_for(&view, cx, |debug| debug.failure.is_some(), WORKER_TIMEOUT);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    visual.run_until_parked();
    assert!(visual.debug_bounds("debug-status").is_some());
    view.read_with(&visual, |view, _| {
        let message = &view.tooltips.content_for("debug-status").unwrap().lines()[0];
        assert!(
            message.contains("vscode-js-debug was not found"),
            "{message}"
        );
        assert!(
            message.contains(missing.join("src/dapDebugServer.js").to_str().unwrap()),
            "{message}"
        );
        assert!(
            message.contains("/support/js-debug/src/dapDebugServer.js"),
            "{message}"
        );
        assert_eq!(view.debug.controller.phase, Phase::Idle);
    });
}

#[gpui::test]
fn a_second_launch_is_refused_while_a_session_is_live(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    launch(&fixture, cx);
    let view = fixture.view(cx);
    view.update(cx, |view, cx| view.debug_reply(DebugReply::Started, cx));
    launch(&fixture, cx);
    view.read_with(cx, |view, _| {
        assert_eq!(view.debug.controller.phase, Phase::Running);
        assert!(!view.can_debug_selected());
        assert_eq!(view.debug_commands().len(), 1);
    });
}

#[gpui::test]
fn old_worker_envelopes_cannot_end_or_pause_the_new_launch(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    launch(&fixture, cx);
    fixture.view(cx).update(cx, |view, cx| {
        let launch = view.debug.controller.launch_id();
        view.debug_act(DebugAction::Restart);
        view.debug_inject(
            SessionEvent::Ended {
                reason: EndReason::Disconnected,
            },
            cx,
        );
        view.debug_reply(DebugReply::Started, cx);
        assert_ne!(view.debug.controller.launch_id(), launch);
        for event in [
            SessionEvent::Stopped {
                session: SessionId::ROOT,
                thread_id: Some(1),
                reason: "breakpoint".into(),
                description: None,
                hit_breakpoint_ids: vec![],
                all_threads_stopped: true,
            },
            SessionEvent::Ended {
                reason: EndReason::Disconnected,
            },
        ] {
            view.update_debug(
                Update {
                    launch,
                    payload: Payload::Event(event),
                },
                cx,
            );
        }
        assert_eq!(view.debug.controller.phase, Phase::Running);
        assert!(view.debug.controller.state.ended.is_none());
    });
}

fn start_real(cx: &mut TestAppContext, name: &str) -> Option<Fixture> {
    start_real_with_source(cx, name, DEBUGGEE)
}

fn start_real_with_source(cx: &mut TestAppContext, name: &str, source: &str) -> Option<Fixture> {
    let fixture = node_fixture(cx, true);
    let view = fixture.view(cx);
    let adapter_env = std::env::var_os(JS_DEBUG_ENV);
    let support = view.read_with(cx, |view, _| {
        view.folder_trust
            .as_ref()
            .unwrap()
            .store()
            .directory()
            .to_owned()
    });
    if let Err(error) = fogbow_dap::locate(None, adapter_env.as_deref(), &support) {
        eprintln!("skipped: {name}: {error}");
        return None;
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    if fogbow_process::find_executable_in(OsStr::new("node"), &path, &fixture.project).is_none() {
        eprintln!("skipped: {name}: node is unavailable on PATH");
        return None;
    }
    if source != DEBUGGEE {
        let file = fixture.project.join("app.js");
        fs::write(&file, source).unwrap();
        view.update(cx, |view, cx| view.open_document(file, cx));
    }
    let row = source
        .lines()
        .position(|line| line.contains("const sum = a + b;"))
        .unwrap();
    let location = (
        fixture.project.join("app.js"),
        u32::try_from(row + 1).unwrap(),
    );
    view.update(cx, |view, cx| {
        view.debug.spawn_worker = true;
        view.run_environment = Some(path);
        view.toggle_breakpoint_at(row, cx);
    });
    launch(&fixture, cx);
    Foundation::debug_wait_for(
        &view,
        cx,
        |debug| {
            debug.phase == Phase::Stopped && debug.paused_location().as_ref() == Some(&location)
        },
        WORKER_TIMEOUT,
    );
    Some(fixture)
}

#[gpui::test]
fn real_js_debug_launch_stops_at_a_breakpoint_and_stop_ends_the_adapter(cx: &mut TestAppContext) {
    let _slot = NODE_DEBUGGEE_SLOT.lock().unwrap();
    let name = "real_js_debug_launch_stops_at_a_breakpoint_and_stop_ends_the_adapter";
    let Some(fixture) = start_real(cx, name) else {
        return;
    };
    let view = fixture.view(cx);
    view.update(cx, |view, _| view.debug_act(DebugAction::Stop));
    Foundation::debug_wait_for(
        &view,
        cx,
        |debug| debug.phase == Phase::Idle && debug.state.ended == Some(EndReason::Disconnected),
        WORKER_TIMEOUT,
    );
}

#[gpui::test]
fn real_quitting_ends_a_live_debug_session(cx: &mut TestAppContext) {
    let _slot = NODE_DEBUGGEE_SLOT.lock().unwrap();
    let Some(fixture) = start_real(cx, "real_quitting_ends_a_live_debug_session") else {
        return;
    };
    let exit = fixture
        .view(cx)
        .read_with(cx, |view, _| view.debug_exit_for_test());
    cx.quit();
    assert!(exit.now_or_never().is_some(), "debug worker survived quit");
}

struct SilentAdapter(libc::pid_t);

impl SilentAdapter {
    fn assert_stopped(&self) {
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        while unsafe { libc::kill(self.0, 0) } == 0 {
            assert!(
                std::time::Instant::now() < deadline,
                "adapter survived shutdown"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for SilentAdapter {
    fn drop(&mut self) {
        unsafe { libc::kill(-self.0, libc::SIGKILL) };
    }
}

fn start_silent_adapter(cx: &mut TestAppContext) -> (Fixture, SilentAdapter) {
    start_fake_adapter(
        cx,
        "#!/bin/sh\nprintf '%s\\n' \"$$\" > adapter.pid.tmp\n/bin/mv adapter.pid.tmp adapter.pid\nexec /bin/sleep 60\n",
        "",
        |_| {},
    )
}

fn start_fake_adapter(
    cx: &mut TestAppContext,
    script: &str,
    server: &str,
    prepare: impl FnOnce(&mut Foundation),
) -> (Fixture, SilentAdapter) {
    use std::os::unix::fs::PermissionsExt;

    let fixture = node_fixture(cx, true);
    let adapter = fixture.project.join("fake-adapter");
    fs::create_dir_all(adapter.join("src")).unwrap();
    fs::write(adapter.join("src/dapDebugServer.js"), server).unwrap();
    let node = adapter.join("node");
    fs::write(&node, script).unwrap();
    fs::set_permissions(node, fs::Permissions::from_mode(0o755)).unwrap();
    let owner = fixture.view(cx);
    owner.update(cx, |view, _| {
        view.debug.spawn_worker = true;
        view.debug.adapter_env = Some(adapter.clone().into());
        view.run_environment = Some(adapter.into());
        prepare(view);
    });
    launch(&fixture, cx);
    let pid = fake_adapter_marker(&fixture, "adapter.pid")
        .trim()
        .parse()
        .unwrap();
    assert!(pid > 1);
    (fixture, SilentAdapter(pid))
}

fn fake_adapter_marker(fixture: &Fixture, name: &str) -> String {
    let marker = fixture.project.join(name);
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    loop {
        if let Ok(value) = fs::read_to_string(&marker) {
            return value;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "adapter did not publish {name}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[gpui::test]
fn stop_during_adapter_startup_ends_the_silent_adapter(cx: &mut TestAppContext) {
    let (fixture, adapter) = start_silent_adapter(cx);
    let view = fixture.view(cx);
    view.update(cx, |view, _| view.debug_act(DebugAction::Stop));
    Foundation::debug_wait_for(
        &view,
        cx,
        |debug| debug.phase == Phase::Idle && debug.state.ended == Some(EndReason::Disconnected),
        Duration::from_secs(3),
    );
    adapter.assert_stopped();
}

#[gpui::test]
fn quit_during_adapter_startup_ends_the_silent_adapter(cx: &mut TestAppContext) {
    let (fixture, adapter) = start_silent_adapter(cx);
    let exit = fixture
        .view(cx)
        .read_with(cx, |view, _| view.debug_exit_for_test());
    cx.quit();
    assert!(exit.now_or_never().is_some(), "debug worker survived quit");
    adapter.assert_stopped();
}

#[gpui::test]
fn quit_during_startup_reaps_a_group_that_ignores_sigterm(cx: &mut TestAppContext) {
    let (fixture, adapter) = start_fake_adapter(
        cx,
        "#!/bin/sh\ntrap '' TERM\n/bin/sleep 60 &\nprintf '%s\\n' \"$!\" > child.pid\nprintf '%s\\n' \"$$\" > adapter.pid.tmp\n/bin/mv adapter.pid.tmp adapter.pid\nwait\n",
        "",
        |_| {},
    );
    let child: libc::pid_t = fake_adapter_marker(&fixture, "child.pid")
        .trim()
        .parse()
        .unwrap();
    assert_eq!(unsafe { libc::getpgid(child) }, adapter.0);
    let exit = fixture
        .view(cx)
        .read_with(cx, |view, _| view.debug_exit_for_test());
    let started = std::time::Instant::now();
    cx.quit();
    assert!(started.elapsed() < crate::project_switch::EXIT_LIMIT);
    assert!(exit.now_or_never().is_some(), "debug worker survived quit");
    assert_ne!(
        unsafe { libc::kill(-adapter.0, 0) },
        0,
        "adapter group survived quit"
    );
    assert_ne!(
        unsafe { libc::kill(child, 0) },
        0,
        "adapter child survived quit"
    );
}

#[gpui::test]
fn quit_interrupts_a_held_live_breakpoint_request(cx: &mut TestAppContext) {
    let (fixture, adapter) = start_held_breakpoint_request(cx);
    let exit = fixture
        .view(cx)
        .read_with(cx, |view, _| view.debug_exit_for_test());
    cx.quit();
    assert!(
        exit.now_or_never().is_some(),
        "debug worker survived quit with a breakpoint request held"
    );
    adapter.assert_stopped();
}

#[gpui::test]
fn stop_interrupts_a_held_live_breakpoint_request(cx: &mut TestAppContext) {
    let (fixture, adapter) = start_held_breakpoint_request(cx);
    let view = fixture.view(cx);
    view.update(cx, |view, _| view.debug_act(DebugAction::Stop));
    Foundation::debug_wait_for(
        &view,
        cx,
        |debug| debug.phase == Phase::Idle && debug.state.ended == Some(EndReason::Disconnected),
        crate::project_switch::EXIT_LIMIT,
    );
    adapter.assert_stopped();
}

fn start_node_adapter(cx: &mut TestAppContext, server: &str) -> (Fixture, SilentAdapter) {
    start_node_adapter_prepared(cx, server, |_| {})
}

fn start_node_adapter_prepared(
    cx: &mut TestAppContext,
    server: &str,
    prepare: impl FnOnce(&mut Foundation),
) -> (Fixture, SilentAdapter) {
    let path_env = std::env::var_os("PATH").unwrap_or_default();
    let node = fogbow_process::find_executable(OsStr::new("node"), &path_env)
        .expect("Node is required by the fake DAP adapter");
    start_fake_adapter(
        cx,
        &format!(
            "#!/bin/sh\nprintf '%s\n' \"$$\" > adapter.pid.tmp\n/bin/mv adapter.pid.tmp adapter.pid\nexec '{}' \"$@\"\n",
            node.display(),
        ),
        server,
        prepare,
    )
}

fn start_held_breakpoint_request(cx: &mut TestAppContext) -> (Fixture, SilentAdapter) {
    let (fixture, adapter) = start_node_adapter(
        cx,
        &breakpoint_adapter("fs.writeFileSync('set-breakpoints-held', 'held'); continue;"),
    );
    let view = fixture.view(cx);
    Foundation::debug_wait_for(
        &view,
        cx,
        |debug| debug.phase == Phase::Running,
        Duration::from_secs(3),
    );
    view.update(cx, |view, cx| {
        view.toggle_breakpoint_at(1, cx);
        view.sync_debug_breakpoints(cx);
    });
    cx.run_until_parked();
    fake_adapter_marker(&fixture, "set-breakpoints-held");
    (fixture, adapter)
}

fn breakpoint_adapter(on_breakpoints: &str) -> String {
    node_adapter(
        &format!("if (request.command === 'setBreakpoints') {{ {on_breakpoints} }}"),
        "",
    )
}

fn node_adapter(on_request: &str, after_reply: &str) -> String {
    r#"
const fs = require('node:fs');
const net = require('node:net');
let seq = 0;
let connections = 0;
const server = net.createServer(socket => {
  /* on connect */
  let input = Buffer.alloc(0);
  socket.on('data', bytes => {
    input = Buffer.concat([input, bytes]);
    while (true) {
      const end = input.indexOf('\r\n\r\n');
      if (end < 0) return;
      const length = Number(input.subarray(0, end).toString().split(':')[1]);
      const next = end + 4 + length;
      if (input.length < next) return;
      const request = JSON.parse(input.subarray(end + 4, next));
      input = input.subarray(next);
      let response = {};
      if (request.type !== 'request') continue;
      /* on request */
      const body = JSON.stringify({
        seq: ++seq, type: 'response', request_seq: request.seq,
        success: true, command: request.command, body: response
      });
      socket.write('Content-Length: ' + Buffer.byteLength(body) + '\r\n\r\n' + body);
      /* after reply */
    }
  });
});
server.listen(process.argv[2], () => console.log('Debug server listening at ' + process.argv[2]));
"#
    .replace("/* on request */", on_request)
    .replace("/* after reply */", after_reply)
}

#[gpui::test]
fn real_js_debug_expands_a_variable_and_evaluates_a_watch(cx: &mut TestAppContext) {
    let _slot = NODE_DEBUGGEE_SLOT.lock().unwrap();
    let name = "real_js_debug_expands_a_variable_and_evaluates_a_watch";
    let Some(fixture) = start_real(cx, name) else {
        return;
    };
    let view = fixture.view(cx);
    Foundation::debug_wait_for(
        &view,
        cx,
        |debug| debug.selected_frame().is_some() && !debug.scopes_pending,
        WORKER_TIMEOUT,
    );
    let local = view.read_with(cx, |view, _| {
        let rows = view.debug.controller.variables.rows();
        rows.first()
            .expect("the paused frame has a local scope")
            .key
            .clone()
    });
    let watch_id = view.update(cx, |view, cx| {
        let mut commands = view.debug.controller.toggle_variable(&local);
        let (id, watch) = view.debug.controller.add_watch("a + b".into());
        commands.extend(watch);
        view.send_debug_commands(commands, cx);
        id
    });
    let a = [local.as_slice(), &["a".into()]].concat();
    let b = [local.as_slice(), &["b".into()]].concat();
    Foundation::debug_wait_for(
        &view,
        cx,
        |debug| {
            debug
                .variables
                .rows()
                .iter()
                .find(|row| row.key == local)
                .is_some_and(|row| !row.loading)
                && debug
                    .watch(watch_id)
                    .is_some_and(|watch| watch.result.is_some())
        },
        WORKER_TIMEOUT,
    );
    let (a, b, sum) = view.read_with(cx, |view, _| {
        let debug = &view.debug.controller;
        (
            debug.variables.get(&a).map(|row| row.value.clone()),
            debug.variables.get(&b).map(|row| row.value.clone()),
            debug
                .watch(watch_id)
                .unwrap()
                .result
                .as_ref()
                .unwrap()
                .as_ref()
                .map(|row| row.value.clone())
                .map_err(Clone::clone),
        )
    });
    view.update(cx, |view, _| view.debug_act(DebugAction::Stop));
    Foundation::debug_wait_for(
        &view,
        cx,
        |debug| debug.phase == Phase::Idle && debug.state.ended == Some(EndReason::Disconnected),
        WORKER_TIMEOUT,
    );
    assert_eq!(
        (a.as_deref(), b.as_deref(), sum.as_deref()),
        (Some("0"), Some("0"), Ok("0"))
    );
}

pub(crate) fn stopped(view: &mut Foundation, cx: &mut gpui::Context<Foundation>) {
    view.debug_reply(DebugReply::Started, cx);
    view.debug_inject(
        SessionEvent::Stopped {
            session: SessionId::ROOT,
            thread_id: Some(7),
            reason: "breakpoint".into(),
            description: None,
            hit_breakpoint_ids: vec![],
            all_threads_stopped: true,
        },
        cx,
    );
}

fn ended(view: &mut Foundation, cx: &mut gpui::Context<Foundation>) {
    view.debug_inject(
        SessionEvent::Ended {
            reason: EndReason::Disconnected,
        },
        cx,
    );
}

fn click(visual: &mut VisualTestContext, target: &'static str) {
    let at = visual.debug_bounds(target).expect(target).center();
    visual.simulate_mouse_down(at, gpui::MouseButton::Left, gpui::Modifiers::default());
    visual.simulate_mouse_up(at, gpui::MouseButton::Left, gpui::Modifiers::default());
    visual.run_until_parked();
}

#[gpui::test]
fn the_debug_window_opens_when_a_launch_starts(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    launch(&fixture, cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    assert!(visual.debug_bounds("debug-window").is_some());
    assert!(visual.debug_bounds("dock-tab-debug").is_some());
}

#[gpui::test]
fn cmd_5_toggles_the_debug_window(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    click(&mut visual, "stripe-debug");
    assert!(visual.debug_bounds("debug-window").is_some());
    visual.simulate_keystrokes("cmd-5");
    visual.run_until_parked();
    assert!(visual.debug_bounds("debug-window").is_none());
    visual.simulate_keystrokes("cmd-5");
    visual.run_until_parked();
    assert!(visual.debug_bounds("debug-window").is_some());
    assert!(visual.debug_bounds("dock-empty").is_some());
}

const BUTTONS: &[(&str, ActionId, DebugAction)] = &[
    ("debug-resume", ActionId::DebugResume, DebugAction::Resume),
    ("debug-pause", ActionId::DebugPause, DebugAction::Pause),
    (
        "debug-step-over",
        ActionId::DebugStepOver,
        DebugAction::StepOver,
    ),
    (
        "debug-step-into",
        ActionId::DebugStepInto,
        DebugAction::StepInto,
    ),
    (
        "debug-step-out",
        ActionId::DebugStepOut,
        DebugAction::StepOut,
    ),
    (
        "debug-restart",
        ActionId::DebugRestart,
        DebugAction::Restart,
    ),
    ("debug-stop", ActionId::DebugStop, DebugAction::Stop),
];

#[gpui::test]
fn toolbar_buttons_follow_the_session_phase(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    launch(&fixture, cx);
    let view = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    let assert_controls = |visual: &mut VisualTestContext, enabled: &[DebugAction]| {
        let context = view.read_with(visual, |view, _| view.action_context());
        for &(target, id, action) in BUTTONS {
            assert_eq!(
                id.spec().enabled(&context, true),
                enabled.contains(&action),
                "{action:?}"
            );
            if !enabled.contains(&action) {
                let before = view.read_with(visual, |view, _| view.debug_commands().len());
                click(visual, target);
                assert_eq!(
                    view.read_with(visual, |view, _| view.debug_commands().len()),
                    before
                );
            }
        }
    };
    assert_controls(&mut visual, &[DebugAction::Restart, DebugAction::Stop]);
    view.update(&mut visual, |view, cx| {
        view.debug_reply(DebugReply::Started, cx);
        view.debug_inject(
            SessionEvent::Thread {
                session: SessionId::ROOT,
                thread_id: 7,
                started: true,
            },
            cx,
        );
    });
    visual.run_until_parked();
    assert_controls(
        &mut visual,
        &[DebugAction::Pause, DebugAction::Restart, DebugAction::Stop],
    );
    view.update(&mut visual, stopped);
    visual.run_until_parked();
    assert_controls(
        &mut visual,
        &[
            DebugAction::Resume,
            DebugAction::StepOver,
            DebugAction::StepInto,
            DebugAction::StepOut,
            DebugAction::Restart,
            DebugAction::Stop,
        ],
    );
}

#[gpui::test]
fn each_toolbar_button_sends_its_command(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let view = fixture.view(cx);
    for &(target, _, action) in BUTTONS {
        launch(&fixture, cx);
        view.update(cx, |view, cx| {
            if action == DebugAction::Pause {
                view.debug_reply(DebugReply::Started, cx);
                view.debug_inject(
                    SessionEvent::Thread {
                        session: SessionId::ROOT,
                        thread_id: 7,
                        started: true,
                    },
                    cx,
                );
            } else {
                stopped(view, cx);
            }
        });
        cx.run_until_parked();
        let expected = view.read_with(cx, |view, _| {
            let controller = &view.debug.controller;
            let ticket = controller.ticket(controller.selected_session().unwrap());
            let thread = 7;
            match action {
                DebugAction::Resume => DebugCommand::Resume { ticket, thread },
                DebugAction::Pause => DebugCommand::Pause { ticket, thread },
                DebugAction::StepOver => DebugCommand::StepOver { ticket, thread },
                DebugAction::StepInto => DebugCommand::StepInto { ticket, thread },
                DebugAction::StepOut => DebugCommand::StepOut { ticket, thread },
                DebugAction::Restart | DebugAction::Stop => DebugCommand::Disconnect,
                DebugAction::Detach => unreachable!("attach-only control"),
            }
        });
        let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
        let before = view.read_with(&visual, |view, _| view.debug_commands().len());
        click(&mut visual, target);
        view.read_with(&visual, |view, _| {
            assert_eq!(view.debug_commands()[before..], [expected])
        });
        view.update(&mut visual, |view, cx| {
            // Prevent a requested restart from starting the next test's session.
            if action == DebugAction::Restart {
                view.debug_act(DebugAction::Stop);
            }
            ended(view, cx);
        });
    }
}

fn add_problems(fixture: &Fixture, cx: &mut TestAppContext) {
    use crate::state::diagnostics::{Diagnostic, Severity};
    use std::sync::Arc;
    fixture.view(cx).update(cx, |view, cx| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        doc.diagnostics.entries = Arc::new(
            [1..2, 5..6]
                .into_iter()
                .map(|range| Diagnostic {
                    server: fogbow_lsp::lifecycle::ServerId(1),
                    range,
                    severity: Severity::Warning,
                    unnecessary: false,
                    deprecated: false,
                    source: None,
                    code: None,
                    message: "Example warning".into(),
                })
                .collect(),
        );
        doc.diagnostics.revision += 1;
        cx.notify();
    });
    cx.run_until_parked();
}

fn caret(fixture: &Fixture, cx: &mut TestAppContext) -> usize {
    fixture.view(cx).read_with(cx, |view, _| {
        view.documents.active().unwrap().selections.selections[0].head
    })
}

#[gpui::test]
fn f8_steps_over_while_debugging_and_goes_to_the_next_problem_otherwise(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let view = fixture.view(cx);
    add_problems(&fixture, cx);
    cx.simulate_keystrokes(fixture.window.into(), "f8");
    cx.run_until_parked();
    assert_eq!(caret(&fixture, cx), 1);
    launch(&fixture, cx);
    view.update(cx, |view, cx| view.debug_reply(DebugReply::Started, cx));
    cx.simulate_keystrokes(fixture.window.into(), "escape");
    cx.run_until_parked();
    cx.simulate_keystrokes(fixture.window.into(), "f8");
    cx.run_until_parked();
    assert_eq!(caret(&fixture, cx), 1, "F8 fell through while running");
    view.update(cx, stopped);
    cx.run_until_parked();
    cx.simulate_keystrokes(fixture.window.into(), "f8");
    cx.run_until_parked();
    assert_eq!(caret(&fixture, cx), 1);
    view.read_with(cx, |view, _| {
        assert!(matches!(
            view.debug_commands().last(),
            Some(DebugCommand::StepOver { thread: 7, .. })
        ));
    });
    view.update(cx, ended);
    cx.run_until_parked();
    cx.simulate_keystrokes(fixture.window.into(), "f8");
    cx.run_until_parked();
    assert_eq!(caret(&fixture, cx), 5);
}

#[gpui::test]
fn shift_f8_goes_to_the_previous_problem_when_not_debugging(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    add_problems(&fixture, cx);
    fixture
        .view(cx)
        .update(cx, |view, cx| view.select_at(5, false, false, cx));
    cx.run_until_parked();
    cx.simulate_keystrokes(fixture.window.into(), "shift-f8");
    cx.run_until_parked();
    assert_eq!(caret(&fixture, cx), 1);
}

#[gpui::test]
fn f7_steps_into_while_debugging_and_goes_to_the_next_change_otherwise(cx: &mut TestAppContext) {
    use crate::state::git_markers::Base;
    use std::sync::Arc;
    let fixture = node_fixture(cx, true);
    let view = fixture.view(cx);
    let before = (0..120)
        .map(|row| format!("const line{row} = 0;\n"))
        .collect::<String>();
    let after = before.replace("line60 = 0", "line60 = 1");
    view.update(cx, |view, cx| {
        view.open_perf_diff(
            fixture.project.join("app.js"),
            Arc::new(Base {
                head: Some(before.into_bytes()),
                ..Default::default()
            }),
            fogbow_text::Buffer::new(&after),
            cx,
        );
    });
    cx.run_until_parked();
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    visual.update(|window, app| {
        window.refresh();
        window.draw(app).clear(app);
    });
    let diff_offset = |visual: &VisualTestContext| {
        view.read_with(visual, |view, _| {
            view.diff_ui(view.documents.active.unwrap())
                .unwrap()
                .scroll
                .0
                .borrow()
                .base_handle
                .offset()
                .y
        })
    };
    assert_eq!(diff_offset(&visual), gpui::Pixels::ZERO);
    visual.simulate_keystrokes("f7");
    visual.run_until_parked();
    assert!(diff_offset(&visual) < gpui::Pixels::ZERO);

    visual.simulate_keystrokes("shift-f9");
    visual.run_until_parked();
    view.update(&mut visual, stopped);
    visual.run_until_parked();
    let before = diff_offset(&visual);
    visual.simulate_keystrokes("f7");
    visual.run_until_parked();
    assert_eq!(diff_offset(&visual), before);
    view.read_with(&visual, |view, _| {
        assert!(matches!(
            view.debug_commands().last(),
            Some(DebugCommand::StepInto { thread: 7, .. })
        ));
    });
}

#[gpui::test]
fn shift_f8_steps_out_and_f9_resumes_while_debugging(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    launch(&fixture, cx);
    let view = fixture.view(cx);
    view.update(cx, stopped);
    cx.run_until_parked();
    cx.simulate_keystrokes(fixture.window.into(), "shift-f8 f9");
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        assert!(
            view.debug_commands().ends_with(&[
                DebugCommand::StepOut {
                    ticket: view
                        .debug
                        .controller
                        .ticket(view.debug.controller.selected_session().unwrap()),
                    thread: 7
                },
                DebugCommand::Resume {
                    ticket: view
                        .debug
                        .controller
                        .ticket(view.debug.controller.selected_session().unwrap()),
                    thread: 7
                },
            ])
        );
    });
}

#[gpui::test]
fn f8_in_the_focused_terminal_reaches_the_terminal_while_debugging(cx: &mut TestAppContext) {
    use crate::{
        state::terminal::Emulator,
        terminal::{Input, Session},
    };
    let fixture = node_fixture(cx, true);
    launch(&fixture, cx);
    let view = fixture.view(cx);
    let (send, receive) = std::sync::mpsc::channel();
    view.update(cx, |view, cx| {
        stopped(view, cx);
        let mut session = Session::scene("Shell", Emulator::new(12, 80, false));
        session.input = Some(send);
        view.terminal_panel(cx)
            .update(cx, |panel, _| panel.sessions.push(session));
    });
    cx.run_until_parked();
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    click(&mut visual, "dock-tab-terminal");
    assert!(view.read_with(&visual, |view, _| view.terminal_focused()));
    let before = view.read_with(&visual, |view, _| view.debug_commands().len());
    for (key, bytes) in [
        ("f7", &b"\x1b[18~"[..]),
        ("f8", &b"\x1b[19~"[..]),
        ("shift-f8", &b"\x1b[19;2~"[..]),
        ("f9", &b"\x1b[20~"[..]),
    ] {
        visual.simulate_keystrokes(key);
        visual.run_until_parked();
        let Input::Bytes(actual) = receive.try_recv().expect(key) else {
            panic!("{key} did not send bytes")
        };
        assert_eq!(actual, bytes);
    }
    assert_eq!(
        view.read_with(&visual, |view, _| view.debug_commands().len()),
        before
    );
}

#[gpui::test]
fn stop_ends_the_session_and_disables_the_toolbar(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    launch(&fixture, cx);
    let view = fixture.view(cx);
    view.update(cx, stopped);
    cx.run_until_parked();
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    click(&mut visual, "debug-stop");
    view.read_with(&visual, |view, _| {
        assert_eq!(view.debug.controller.phase, Phase::Ending);
        assert_eq!(
            view.debug_commands().last(),
            Some(&DebugCommand::Disconnect)
        );
    });
    view.update(&mut visual, ended);
    visual.run_until_parked();
    assert!(visual.debug_bounds("dock-empty").is_some());
    view.read_with(&visual, |view, _| {
        let context = view.action_context();
        assert!(
            BUTTONS
                .iter()
                .all(|(_, id, _)| !id.spec().enabled(&context, true))
        );
    });
}

#[gpui::test]
fn restart_relaunches_the_same_configuration(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    launch(&fixture, cx);
    let view = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    click(&mut visual, "debug-restart");
    view.update(&mut visual, ended);
    view.read_with(&visual, |view, _| {
        let [
            first @ DebugCommand::Launch(_),
            DebugCommand::Disconnect,
            second @ DebugCommand::Launch(_),
        ] = view.debug_commands()
        else {
            panic!("unexpected restart commands: {:?}", view.debug_commands());
        };
        assert_eq!(first, second);
        assert_eq!(view.debug.controller.phase, Phase::Starting);
    });
}

#[gpui::test]
fn the_frames_list_shows_the_stopped_threads_frames(cx: &mut TestAppContext) {
    use fogbow_dap::protocol::StackFrame;
    let fixture = node_fixture(cx, true);
    launch(&fixture, cx);
    let view = fixture.view(cx);
    view.update(cx, |view, cx| {
        stopped(view, cx);
        let controller = &view.debug.controller;
        let ticket = controller.ticket(controller.selected_session().unwrap());
        let frame = |name: &str| StackFrame {
            id: 1,
            name: name.into(),
            source: None,
            line: 3,
            column: 1,
        };
        for (thread, names) in [(1, vec!["other"]), (7, vec!["start", "<module>"])] {
            view.debug_reply(
                DebugReply::Frames {
                    ticket,
                    thread,
                    result: Ok(names.into_iter().map(frame).collect()),
                },
                cx,
            );
        }
    });
    cx.run_until_parked();
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    for id in ["debug-frame-0", "debug-frame-1"] {
        assert!(visual.debug_bounds(id).is_some(), "{id}");
    }
    view.read_with(&visual, |view, _| {
        assert_eq!(
            view.debug_frames()
                .iter()
                .map(|frame| frame.name.as_str())
                .collect::<Vec<_>>(),
            ["start", "<module>"]
        );
    });
}

#[gpui::test]
fn typing_in_the_console_tab_never_edits_the_document(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    launch(&fixture, cx);
    let view = fixture.view(cx);
    view.update(cx, |view, cx| {
        view.debug_reply(DebugReply::Started, cx);
        view.debug_inject(
            SessionEvent::Thread {
                session: SessionId::ROOT,
                thread_id: 7,
                started: true,
            },
            cx,
        );
        view.debug_inject(
            SessionEvent::Output {
                session: SessionId::ROOT,
                category: fogbow_dap::OutputCategory::Stdout,
                text: "Started server\n".into(),
                source: None,
                line: None,
                variables_reference: 0,
            },
            cx,
        )
    });
    cx.run_until_parked();
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    click(&mut visual, "debug-tab-console");
    assert!(visual.debug_bounds("debug-console").is_some());
    assert!(visual.debug_bounds("debug-toolbar").is_none());
    click(&mut visual, "debug-console-input");
    visual.simulate_input("x");
    visual.simulate_keystrokes("enter");
    visual.run_until_parked();
    view.read_with(&visual, |view, _| {
        assert!(matches!(
            view.debug.controller.console_row(0),
            Some(crate::state::debug_console::RowView::Text { text, .. })
                if text == "Started server"
        ));
        assert!(matches!(
            view.debug_commands().last(),
            Some(DebugCommand::ConsoleEvaluate { expression, .. }) if expression == "x"
        ));
        assert_eq!(view.debug_commands().len(), 2);
        assert_eq!(
            view.documents
                .active()
                .unwrap()
                .buffer
                .as_ref()
                .unwrap()
                .to_string(),
            DEBUGGEE
        );
    });
}

#[gpui::test]
fn debug_window_scenes_arrange_and_paint_in_both_themes(cx: &mut TestAppContext) {
    use crate::{
        state::{scenes::DebugScene, theme::Appearance},
        theme_adapter::ThemeAdapter,
    };
    for theme in [Appearance::Dark, Appearance::Light] {
        for (kind, selector) in [
            (DebugScene::WindowPaused, "debug-frame-1"),
            (DebugScene::Console, "debug-console"),
            (DebugScene::WindowEmpty, "dock-empty"),
            (DebugScene::TestPaused, "debug-frame-1"),
        ] {
            let fixture = node_fixture(cx, true);
            let (file, source) = if kind == DebugScene::TestPaused {
                (
                    crate::test_scenes::DEBUG_TEST_FILE,
                    crate::test_scenes::DEBUG_TEST_SOURCE,
                )
            } else {
                ("server.js", DEBUGGEE)
            };
            fs::write(fixture.project.join(file), source).unwrap();
            cx.update(|app| app.set_global(ThemeAdapter::new(theme)));
            let view = fixture.view(cx);
            let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
            for _ in 0..3 {
                visual.update(|window, app| {
                    view.update(app, |view, cx| {
                        if !view.debug_scene_ready(kind) {
                            view.arrange_debug_scene(kind, &fixture.project, window, cx);
                        }
                    })
                });
                visual.run_until_parked();
            }
            assert!(
                view.read_with(&visual, |view, _| view.debug_scene_ready(kind)),
                "{kind:?}"
            );
            assert!(
                visual.debug_bounds(selector).is_some(),
                "{kind:?} {selector}"
            );
            if kind == DebugScene::TestPaused {
                assert!(band(&mut visual).is_some());
            }
        }
    }
}

pub(crate) fn frames_at(
    view: &mut Foundation,
    path: &std::path::Path,
    line: u32,
    cx: &mut gpui::Context<Foundation>,
) {
    use fogbow_dap::protocol::{Source, StackFrame};

    let controller = &view.debug.controller;
    let ticket = controller.ticket(controller.selected_session().unwrap());
    view.debug_reply(
        DebugReply::Frames {
            ticket,
            thread: 7,
            result: Ok(vec![StackFrame {
                id: 1,
                name: "start".into(),
                source: Some(Source {
                    name: None,
                    path: Some(path.to_str().unwrap().into()),
                }),
                line,
                column: 1,
            }]),
        },
        cx,
    );
}

fn band(visual: &mut VisualTestContext) -> Option<gpui::Bounds<gpui::ScaledPixels>> {
    visual.update(|window, app| {
        window.refresh();
        window.draw(app).clear(app);
        let ink = crate::theme_adapter::color(
            app.global::<crate::theme_adapter::ThemeAdapter>()
                .theme
                .color
                .editor_paused_line,
        );
        window
            .painted_quads()
            .into_iter()
            .find(|quad| quad.background == ink.into())
            .map(|quad| quad.bounds)
    })
}

#[gpui::test]
fn a_stop_highlights_the_paused_line_and_reveals_it(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let view = fixture.view(cx);
    let path = fixture.project.join("long.js");
    fs::write(&path, "console.log('line');\n".repeat(180)).unwrap();
    view.update(cx, |view, cx| view.open_document(path.clone(), cx));
    cx.run_until_parked();
    launch(&fixture, cx);
    view.update(cx, |view, cx| {
        stopped(view, cx);
        frames_at(view, &path, 151, cx);
    });
    cx.run_until_parked();
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    let bounds = band(&mut visual).expect("paused line fill");
    let editor = visual.debug_bounds("editor-region").unwrap();
    assert!(bounds.size.width.as_f32() >= f32::from(editor.size.width));
    view.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(view.paused_row(doc), Some(150));
        assert!(doc.viewport.borrow().visible.contains(&150));
        assert_eq!(
            doc.selections.selections[0].head,
            doc.buffer.as_ref().unwrap().line_to_byte(150)
        );
    });
}

#[gpui::test]
fn a_stop_in_an_unopened_file_opens_it(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let view = fixture.view(cx);
    let path = fixture.project.join("server.js");
    fs::write(&path, "const port = 3000;\nconsole.log(port);\n").unwrap();
    launch(&fixture, cx);
    view.update(cx, |view, cx| {
        assert!(!view.documents.tabs.iter().any(|doc| doc.path == path));
        stopped(view, cx);
        frames_at(view, &path, 2, cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.path, path);
        assert_eq!(view.paused_row(doc), Some(1));
        assert_eq!(doc.selections.selections[0].head, 19);
    });
}

#[gpui::test]
fn a_stop_inside_a_fold_unfolds_to_the_line(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let view = fixture.view(cx);
    let path = fixture.project.join("app.js");
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    visual.update(|window, app| {
        view.update(app, |view, cx| {
            assert!(view.active_syntax_ready());
            view.focus_editor(window, cx);
            view.select_at(0, false, false, cx);
            view.editor_command(ActionId::Fold, window, cx);
        })
    });
    visual.run_until_parked();
    assert!(view.read_with(&visual, |view, _| {
        view.documents.active().unwrap().folds.header(0).is_some()
    }));
    visual.simulate_keystrokes("shift-f9");
    visual.run_until_parked();
    view.update(&mut visual, |view, cx| {
        stopped(view, cx);
        frames_at(view, &path, 2, cx);
    });
    visual.run_until_parked();
    assert!(band(&mut visual).is_some());
    assert!(view.read_with(&visual, |view, _| {
        view.documents.active().unwrap().folds.header(0).is_none()
    }));
}

#[gpui::test]
fn resume_clears_the_paused_line(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let view = fixture.view(cx);
    launch(&fixture, cx);
    view.update(cx, |view, cx| {
        stopped(view, cx);
        frames_at(view, &fixture.project.join("app.js"), 2, cx);
    });
    cx.run_until_parked();
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    assert!(band(&mut visual).is_some());
    visual.simulate_keystrokes("f9");
    view.update(&mut visual, |view, cx| {
        let Some(DebugCommand::Resume { ticket, thread }) = view.debug_commands().last().cloned()
        else {
            panic!("missing Resume command");
        };
        view.debug_reply(
            DebugReply::Control {
                ticket,
                thread,
                action: DebugAction::Resume,
                result: Ok(()),
            },
            cx,
        );
    });
    visual.run_until_parked();
    assert!(band(&mut visual).is_none());
}

#[gpui::test]
fn a_resume_before_source_open_completes_drops_the_navigation(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let view = fixture.view(cx);
    let path = fixture.project.join("unopened.js");
    fs::write(&path, "console.log('unopened');\n").unwrap();
    launch(&fixture, cx);
    view.update(cx, |view, cx| {
        stopped(view, cx);
        frames_at(view, &path, 1, cx);
        view.debug_inject(
            SessionEvent::Continued {
                session: SessionId::ROOT,
                thread_id: 7,
                all_threads_continued: true,
            },
            cx,
        );
    });
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        assert!(view.documents.tabs.iter().all(|doc| doc.path != path));
        assert!(view.debug.controller.paused_location().is_none());
    });
}

#[gpui::test]
fn toggling_a_breakpoint_while_live_resends_that_file_once(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let view = fixture.view(cx);
    let path = fixture.project.join("app.js");
    launch(&fixture, cx);
    view.update(cx, |view, cx| {
        view.debug_reply(DebugReply::Started, cx);
        view.toggle_breakpoint_at(2, cx);
        view.toggle_breakpoint_at(4, cx);
        view.toggle_breakpoint_enabled_at(4, cx);
    });
    cx.run_until_parked();
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    band(&mut visual);
    band(&mut visual);
    view.read_with(&visual, |view, _| {
        assert!(matches!(view.debug_commands(), [DebugCommand::Launch(_), DebugCommand::SetBreakpoints { path: sent, breakpoints, .. }] if *sent == path && breakpoints.iter().map(|bp| bp.line).eq([3])));
    });
    visual.simulate_keystrokes("escape cmd-up enter");
    visual.run_until_parked();
    view.read_with(&visual, |view, _| {
        assert!(matches!(view.debug_commands().last(), Some(DebugCommand::SetBreakpoints { path: sent, breakpoints, .. }) if *sent == path && breakpoints.iter().map(|bp| bp.line).eq([4])));
    });
    view.update(&mut visual, |view, cx| view.toggle_breakpoint_at(3, cx));
    visual.run_until_parked();
    view.read_with(&visual, |view, _| {
        assert!(matches!(view.debug_commands().last(), Some(DebugCommand::SetBreakpoints { path: sent, breakpoints, .. }) if *sent == path && breakpoints.is_empty()));
        assert_eq!(view.debug_commands().len(), 4);
    });
}

#[gpui::test]
fn a_stop_in_a_child_session_highlights_its_line(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    launch(&fixture, cx);
    let path = fixture.project.join("app.js");
    let view = fixture.view(cx);
    let child = SessionId(2);
    view.update(cx, |view, cx| {
        view.debug_reply(DebugReply::Started, cx);
        view.debug_inject(
            SessionEvent::ChildStarted {
                session: child,
                parent: SessionId::ROOT,
                name: "npm script".into(),
            },
            cx,
        );
        view.debug_inject(
            SessionEvent::Stopped {
                session: child,
                thread_id: Some(7),
                reason: "breakpoint".into(),
                description: None,
                hit_breakpoint_ids: vec![1],
                all_threads_stopped: true,
            },
            cx,
        );
        assert_eq!(
            view.debug
                .controller
                .selected_session()
                .map(|entry| entry.id),
            Some(child)
        );
        frames_at(view, &path, 2, cx);
    });
    cx.run_until_parked();
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    assert!(band(&mut visual).is_some());
    view.read_with(&visual, |view, _| {
        assert_eq!(view.paused_row(view.documents.active().unwrap()), Some(1));
    });
}

fn real_runner_debug_stops(kind: fogbow_test::RunnerKind, name: &str, prefix_collision: bool) {
    use fogbow_dap::{LaunchConfig, LaunchTarget, Session, protocol::SourceBreakpoint};
    use fogbow_project::TrustStore;
    use fogbow_test::{Status, debug_command, detect, parse_report};
    use std::{path::Path, time::Instant};

    let _slot = crate::test_runs_tests::fixture_slot(kind)
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let runner_name = kind.name();
    let prepared = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures")
        .join(format!("{runner_name}-sample"));
    if !prepared
        .join("node_modules/.bin")
        .join(runner_name)
        .is_file()
    {
        eprintln!("skipped: {name}: run fixtures/{runner_name}-sample/prepare.sh");
        return;
    }
    let path_env = std::env::var_os("PATH").unwrap_or_default();
    if fogbow_process::find_executable(OsStr::new("node"), &path_env).is_none() {
        eprintln!("skipped: {name}: node is not on PATH");
        return;
    }
    let app_support = std::env::home_dir()
        .map(|home| {
            use fogbow_project::migration::{legacy_support_root, support_root};
            let current = support_root(&home);
            if current.exists() {
                current
            } else {
                legacy_support_root(&home)
            }
        })
        .unwrap_or_default();
    let adapter_env = std::env::var_os(JS_DEBUG_ENV);
    let adapter = match fogbow_dap::locate(None, adapter_env.as_deref(), &app_support) {
        Ok(adapter) => adapter,
        Err(error) => {
            eprintln!("skipped: {name}: {error}");
            return;
        }
    };

    let project = tempfile::tempdir().unwrap();
    let root = project.path().canonicalize().unwrap();
    // The debugger confines its program to the trusted project. Copy runner dependencies
    // so the entry resolves there and Vitest writes any caches into the temp project.
    assert!(
        std::process::Command::new("/bin/cp")
            .arg("-R")
            .arg(prepared.join("node_modules"))
            .arg(&root)
            .status()
            .unwrap()
            .success()
    );
    fs::copy(prepared.join("package.json"), root.join("package.json")).unwrap();
    fs::create_dir(root.join("src")).unwrap();
    let file = if prefix_collision {
        let file = root.join("src/a.test.ts");
        for (path, marker) in [
            (file.clone(), "selected-marker"),
            (root.join("src/a.test.ts.extra.test.ts"), "extra-marker"),
        ] {
            fs::write(
                path,
                format!(
                    "import {{ writeFileSync }} from 'node:fs';\n\
                     import {{ describe, expect, test }} from 'vitest';\n\
                     describe('math', () => describe('add', () => test('adds two numbers', () => {{\n\
                       expect(1 + 2).toBe(3);\n\
                       writeFileSync('{marker}', 'executed');\n\
                     }})));\n"
                ),
            )
            .unwrap();
        }
        file
    } else {
        let file = root.join("src/math.test.js");
        fs::copy(prepared.join("src/math.test.js"), &file).unwrap();
        file
    };
    let line = fs::read_to_string(&file)
        .unwrap()
        .lines()
        .position(|line| line.contains("expect(1 + 2).toBe(3);"))
        .map(|row| u32::try_from(row + 1).unwrap())
        .unwrap();
    let support = tempfile::tempdir().unwrap();
    let mut trust = TrustStore::load(support.path());
    trust.trust(&root).unwrap();
    let runner = detect(&root, &root).unwrap().unwrap();
    assert_eq!(runner.kind, kind);
    let chain = ["math", "add", "adds two numbers"].map(str::to_owned);
    let (entry, args) = debug_command(
        &root,
        &runner,
        &file,
        None,
        &[chain.to_vec()],
        &Default::default(),
    )
    .unwrap();
    let mut args = args
        .into_iter()
        .map(|arg| arg.into_string().unwrap())
        .collect::<Vec<_>>();
    let report_path = support.path().join("jest-result.json");
    if kind == fogbow_test::RunnerKind::Jest {
        // js-debug captures console calls by default. Persist Jest's test verdict here.
        args.extend([
            "--json".into(),
            format!("--outputFile={}", report_path.display()),
        ]);
    }

    let (session, events) = Session::launch(
        &adapter,
        LaunchConfig {
            project_root: &root,
            target: LaunchTarget::Program(&entry),
            args: &args,
            cwd: &runner.package_dir,
            stop_on_entry: false,
            path_env: &path_env,
            breakpoints: vec![(file.clone(), vec![SourceBreakpoint::line(line)])],
            exception_filters: Vec::new(),
        },
        &trust,
    )
    .unwrap();

    let mut seen = Vec::new();
    let deadline = Instant::now() + WORKER_TIMEOUT;
    let mut stopped = false;
    loop {
        let event = events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap_or_else(|error| panic!("{name}: {error}; events: {seen:#?}"));
        seen.push(event.clone());
        match event {
            SessionEvent::Stopped {
                session: id,
                thread_id: Some(thread),
                reason,
                ..
            } if reason == "breakpoint" => {
                if kind == fogbow_test::RunnerKind::Vitest {
                    assert!(seen.iter().any(|event| {
                        matches!(event, SessionEvent::ChildStarted { session, .. } if *session == id)
                    }), "{seen:#?}");
                }
                let frames = session
                    .stack_trace(id, thread)
                    .wait(WORKER_TIMEOUT)
                    .unwrap_or_else(|error| panic!("{name}: {error}; events: {seen:#?}"));
                let frame = frames.first().expect("breakpoint frame");
                assert_eq!(frame.line, line, "{frame:?}; events: {seen:#?}");
                assert_eq!(
                    frame
                        .source
                        .as_ref()
                        .and_then(|source| source.path.as_deref()),
                    file.to_str(),
                    "{frame:?}; events: {seen:#?}",
                );
                stopped = true;
                eprintln!("{name}: {id:?} stopped at {}:{line}", file.display());
                session.continue_(id, thread).wait(WORKER_TIMEOUT).unwrap();
            }
            SessionEvent::Ended { reason } => {
                assert!(
                    stopped,
                    "{name}: session ended before breakpoint; events: {seen:#?}"
                );
                assert_eq!(reason, EndReason::Terminated, "{seen:#?}");
                break;
            }
            _ => {}
        }
    }
    if prefix_collision {
        assert_eq!(
            fs::read_to_string(root.join("selected-marker")).unwrap(),
            "executed",
        );
        assert!(
            !root.join("extra-marker").exists(),
            "Vitest executed the other file with the matching path prefix",
        );
    }
    if kind == fogbow_test::RunnerKind::Jest {
        let bytes = fs::read(&report_path)
            .unwrap_or_else(|error| panic!("{name}: no Jest result: {error}; events: {seen:#?}"));
        let report = parse_report(&bytes).unwrap();
        let [result] = report.files.as_slice() else {
            panic!("{name}: expected exactly one file; result: {report:#?}");
        };
        assert_eq!(result.path, file);
        assert!(!result.failed, "{report:#?}");
        let passed = result
            .tests
            .iter()
            .filter(|test| test.status == Status::Passed);
        assert_eq!(
            passed.map(|test| test.names.as_slice()).collect::<Vec<_>>(),
            [chain.as_slice()]
        );
        eprintln!("{name}: Jest reported the selected test passed after resume");
    }
}

#[test]
fn real_jest_debug_stops_inside_a_test() {
    real_runner_debug_stops(
        fogbow_test::RunnerKind::Jest,
        "real_jest_debug_stops_inside_a_test",
        false,
    );
}

#[test]
fn real_vitest_debug_stops_inside_a_test() {
    real_runner_debug_stops(
        fogbow_test::RunnerKind::Vitest,
        "real_vitest_debug_stops_inside_a_test",
        false,
    );
}

#[test]
#[ignore = "known limitation: vitest positional filters match substrings (follow-up)"]
fn real_vitest_debug_runs_only_the_selected_file() {
    real_runner_debug_stops(
        fogbow_test::RunnerKind::Vitest,
        "real_vitest_debug_runs_only_the_selected_file",
        true,
    );
}

#[gpui::test]
fn undo_and_redo_while_live_resend_the_breakpoint_at_its_current_line(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let view = fixture.view(cx);
    let path = fixture.project.join("app.js");
    launch(&fixture, cx);
    view.update(cx, |view, cx| {
        view.debug_reply(DebugReply::Started, cx);
        view.toggle_breakpoint_at(2, cx);
    });
    cx.run_until_parked();
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    let sent = |visual: &mut VisualTestContext, keys: &str| {
        if !keys.is_empty() {
            visual.simulate_keystrokes(keys);
        }
        visual.run_until_parked();
        band(visual);
        view.read_with(visual, |view, _| match view.debug_commands().last() {
            Some(DebugCommand::SetBreakpoints {
                path: sent,
                breakpoints,
                ..
            }) if *sent == path => breakpoints.iter().map(|bp| bp.line).collect::<Vec<_>>(),
            other => panic!("expected breakpoints for app.js, got {other:?}"),
        })
    };
    assert_eq!(sent(&mut visual, ""), [3]);
    assert_eq!(sent(&mut visual, "escape cmd-up enter"), [4]);
    assert_eq!(sent(&mut visual, "cmd-z"), [3]);
    assert_eq!(sent(&mut visual, "cmd-shift-z"), [4]);
}

#[gpui::test]
fn a_logpoint_on_an_adapter_without_log_points_is_not_sent_and_shows_unsupported(
    cx: &mut TestAppContext,
) {
    use crate::state::breakpoints::Options;
    use fogbow_dap::protocol::UNSUPPORTED_LOG_POINTS;

    let script = breakpoint_adapter(
        r#"
        const sent = request.arguments.breakpoints;
        fs.writeFileSync('set-breakpoints-sent', JSON.stringify(sent));
        response = {breakpoints: sent.map(bp => ({line: bp.line, verified: true}))};
    "#,
    );
    let (fixture, adapter) = start_node_adapter(cx, &script);
    let view = fixture.view(cx);
    let path = fixture.project.join("app.js");
    Foundation::debug_wait_for(
        &view,
        cx,
        |debug| debug.phase == Phase::Running,
        WORKER_TIMEOUT,
    );
    view.update(cx, |view, cx| {
        view.toggle_breakpoint_at(1, cx);
        view.toggle_breakpoint_at(2, cx);
        let id = view.documents.active.unwrap();
        view.documents.get_mut(id).unwrap().breakpoints.set_options(
            1,
            Options {
                log_message: Some("Value: {value}".into()),
                ..Options::default()
            },
        );
        view.sync_debug_breakpoints(cx);
    });
    Foundation::debug_wait_for(
        &view,
        cx,
        |debug| debug.verified(&path, 1).is_some(),
        WORKER_TIMEOUT,
    );

    let sent: serde_json::Value =
        serde_json::from_str(&fake_adapter_marker(&fixture, "set-breakpoints-sent")).unwrap();
    assert_eq!(sent, serde_json::json!([{"line": 3}]));
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    band(&mut visual);
    view.read_with(&visual, |view, _| {
        assert_eq!(view.debug.controller.verified(&path, 0), Some(false));
        assert_eq!(view.debug.controller.verified(&path, 1), Some(true));
        assert_eq!(
            view.debug.controller.message(&path, 0),
            Some(UNSUPPORTED_LOG_POINTS)
        );
        assert_eq!(
            view.tooltips
                .content_for("breakpoint-row-1")
                .map(|content| content.lines()),
            Some(vec![UNSUPPORTED_LOG_POINTS.to_owned()])
        );
    });
    cx.quit();
    adapter.assert_stopped();
}

#[gpui::test]
fn enabled_exception_filters_reach_the_adapter_in_the_handshake(cx: &mut TestAppContext) {
    let script = node_adapter(
        r#"
      if (request.command === 'initialize') {
        response = {exceptionBreakpointFilters: connection === 0
          ? [{filter: 'caught', label: 'Caught Exceptions'}]
          : [{filter: 'uncaught', label: 'Uncaught Exceptions', description: 'Stops at unhandled throws'}]};
      }
      if (request.command === 'setExceptionBreakpoints') {
        const marker = `exceptions-${connection}-${++exceptionRequests}`;
        fs.writeFileSync(marker + '.tmp', JSON.stringify(request.arguments));
        fs.renameSync(marker + '.tmp', marker);
      }
"#,
        r#"
      if (connection === 0 && (request.command === 'launch'
          || (request.command === 'setExceptionBreakpoints' && exceptionRequests === 2))) {
        const reverse = JSON.stringify({
          seq: ++seq, type: 'request', command: 'startDebugging',
          arguments: {request: 'launch', configuration: {name: 'Child', type: 'pwa-node'}}
        });
        socket.write('Content-Length: ' + Buffer.byteLength(reverse) + '\r\n\r\n' + reverse);
      }
"#,
    ).replace("/* on connect */", "const connection = connections++; let exceptionRequests = 0;");
    let (fixture, adapter) = start_node_adapter_prepared(cx, &script, |view| {
        assert!(
            view.debug
                .controller
                .toggle_exception_filter("uncaught")
                .is_empty()
        );
    });
    let read = |name| {
        serde_json::from_str::<serde_json::Value>(&fake_adapter_marker(&fixture, name)).unwrap()
    };
    assert_eq!(read("exceptions-0-1"), serde_json::json!({"filters": []}));
    assert_eq!(
        read("exceptions-1-1"),
        serde_json::json!({"filters": ["uncaught"]})
    );

    let view = fixture.view(cx);
    Foundation::debug_wait_for(
        &view,
        cx,
        |debug| {
            debug.phase == Phase::Running
                && debug.state.session(SessionId(1)).is_some_and(|child| {
                    child
                        .capabilities
                        .exception_filters
                        .iter()
                        .any(|filter| filter.filter == "uncaught")
                })
        },
        WORKER_TIMEOUT,
    );
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    visual.simulate_keystrokes("cmd-shift-f8");
    band(&mut visual);
    let caught = visual
        .debug_bounds("debug-exception-filter-caught")
        .unwrap();
    assert!(
        visual
            .debug_bounds("debug-exception-filter-uncaught")
            .is_some()
    );
    visual.simulate_click(caught.center(), Default::default());
    assert_eq!(
        read("exceptions-0-2"),
        serde_json::json!({"filters": ["caught"]})
    );
    let uncaught = serde_json::json!({"filters": ["uncaught"]});
    assert_eq!(read("exceptions-1-2"), uncaught);
    assert_eq!(read("exceptions-2-1"), uncaught);
    cx.quit();
    adapter.assert_stopped();
}

fn submit_console(view: &mut Foundation, expression: &str, cx: &mut gpui::Context<Foundation>) {
    let commands = view.debug.controller.console_submit(expression);
    assert!(matches!(
        commands.as_slice(),
        [DebugCommand::ConsoleEvaluate { .. }]
    ));
    view.send_debug_commands(commands, cx);
}

fn console_has_value(debug: &crate::state::debug::DebugController, expected: &str) -> bool {
    (0..debug.console().len()).any(|index| {
        matches!(
            debug.console_row(index),
            Some(crate::state::debug_console::RowView::Value { value, .. }) if value == expected
        )
    })
}

#[gpui::test]
fn console_evaluate_while_running_sends_no_frame_id(cx: &mut TestAppContext) {
    let script = node_adapter(
        r#"
      if (request.command === 'evaluate') {
        fs.writeFileSync('console-evaluate.json', JSON.stringify(request.arguments));
        response = {result: '42', variablesReference: 0};
      }
"#,
        r#"
      if (request.command === 'launch') {
        const event = JSON.stringify({
          seq: ++seq, type: 'event', event: 'thread', body: {reason: 'started', threadId: 7}
        });
        socket.write('Content-Length: ' + Buffer.byteLength(event) + '\r\n\r\n' + event);
      }
"#,
    );
    let (fixture, adapter) = start_node_adapter(cx, &script);
    let view = fixture.view(cx);
    Foundation::debug_wait_for(
        &view,
        cx,
        |debug| debug.console_input_state() == crate::state::debug::ConsoleInputState::Running,
        WORKER_TIMEOUT,
    );
    view.update(cx, |view, cx| submit_console(view, "6 * 7", cx));
    Foundation::debug_wait_for(
        &view,
        cx,
        |debug| console_has_value(debug, "42"),
        WORKER_TIMEOUT,
    );
    let arguments: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(fixture.project.join("console-evaluate.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        arguments,
        serde_json::json!({"expression": "6 * 7", "context": "repl"})
    );
    cx.quit();
    adapter.assert_stopped();
}

#[gpui::test]
fn real_js_debug_console_evaluates_while_paused_and_while_running(cx: &mut TestAppContext) {
    let _slot = NODE_DEBUGGEE_SLOT.lock().unwrap();
    let name = "real_js_debug_console_evaluates_while_paused_and_while_running";
    let (function, _) = DEBUGGEE.split_once("let total").unwrap();
    let source = format!("{function}add(20, 22);\nsetInterval(() => {{}}, 60_000);\n");
    let Some(fixture) = start_real_with_source(cx, name, &source) else {
        return;
    };
    let view = fixture.view(cx);
    view.update(cx, |view, cx| submit_console(view, "a + b", cx));
    Foundation::debug_wait_for(
        &view,
        cx,
        |debug| console_has_value(debug, "42"),
        WORKER_TIMEOUT,
    );
    view.update(cx, |view, _| view.debug_act(DebugAction::Resume));
    Foundation::debug_wait_for(
        &view,
        cx,
        |debug| debug.console_input_state() == crate::state::debug::ConsoleInputState::Running,
        WORKER_TIMEOUT,
    );
    view.update(cx, |view, cx| submit_console(view, "process.pid > 0", cx));
    Foundation::debug_wait_for(
        &view,
        cx,
        |debug| console_has_value(debug, "true"),
        WORKER_TIMEOUT,
    );
    view.update(cx, |view, _| view.debug_act(DebugAction::Stop));
    Foundation::debug_wait_for(
        &view,
        cx,
        |debug| debug.phase == Phase::Idle && debug.state.ended == Some(EndReason::Disconnected),
        WORKER_TIMEOUT,
    );
}

#[gpui::test]
fn real_js_debug_completes_a_member_in_a_multiline_console_input(cx: &mut TestAppContext) {
    let _slot = NODE_DEBUGGEE_SLOT.lock().unwrap();
    let name = "real_js_debug_completes_a_member_in_a_multiline_console_input";
    let source = DEBUGGEE
        .replace(
            "  const sum",
            "  const o = {alpha: 1, 'alpha-key': 2, atom: 3};\n  const sum",
        )
        .replace("return sum;", "return sum + o.alpha - 1;");
    let Some(fixture) = start_real_with_source(cx, name, &source) else {
        return;
    };
    let view = fixture.view(cx);
    // Astral characters precede the member on both lines. The suffix after
    // the caret distinguishes a one-based UTF-16 column from adjacent offsets.
    let text = "const marker = '😀';\n/*😀*/o.alZ";
    let dot = text.rfind(".alZ").unwrap();
    let completed = std::rc::Rc::new(std::cell::Cell::new(false));
    let _subscription = cx.update(|app| {
        let completed = completed.clone();
        app.observe(&view, move |view, app| {
            completed.set(
                view.read(app)
                    .debug
                    .console_completion
                    .as_ref()
                    .is_none_or(|request| request.list.is_some()),
            );
        })
    });
    view.update(cx, |view, cx| {
        let input = &mut view.debug.console_input.input;
        *input = crate::state::line_input::LineInput::multiline(text);
        input.selections = fogbow_text::SelectionSet::caret(dot + ".al".len());
        view.debug.request_console_completion();
        assert!(view.debug.console_completion.is_some());
        cx.notify();
    });
    Foundation::debug_wait_for(&view, cx, |_| completed.get(), WORKER_TIMEOUT);
    let items = view.read_with(cx, |view, _| {
        view.debug
            .console_completion
            .as_ref()
            .map(|request| request.items.clone())
    });
    view.update(cx, |view, _| view.debug_act(DebugAction::Stop));
    Foundation::debug_wait_for(
        &view,
        cx,
        |debug| debug.phase == Phase::Idle && debug.state.ended == Some(EndReason::Disconnected),
        WORKER_TIMEOUT,
    );
    let items = items.expect("js-debug should return member completions in the paused frame");
    assert!(items.iter().any(|item| item.label == "alpha"), "{items:?}");
    assert!(!items.iter().any(|item| item.label == "atom"), "{items:?}");
    let bracketed = items
        .iter()
        .find(|item| item.label == "alpha-key")
        .expect("bracketed member");
    assert_eq!(
        bracketed.start,
        Some(text[..dot].encode_utf16().count() as u32)
    );
    assert_eq!(
        fogbow_dap::completion_range(text, bracketed),
        Some(dot..dot + 1)
    );
}

#[gpui::test]
fn inline_values_expire_on_the_debug_timer(cx: &mut TestAppContext) {
    use fogbow_dap::protocol::{Scope, Variable};

    let fixture = node_fixture(cx, true);
    launch(&fixture, cx);
    let view = fixture.view(cx);
    let path = fixture.project.join("app.js");
    view.update(cx, |view, cx| {
        stopped(view, cx);
        frames_at(view, &path, 4, cx);
        let controller = &view.debug.controller;
        let ticket = controller.ticket(controller.selected_session().unwrap());
        assert!(
            view.debug_commands()
                .contains(&DebugCommand::InlineScopes { ticket, frame: 1 })
        );
        view.debug_reply(
            DebugReply::InlineScopes {
                ticket,
                frame: 1,
                result: Ok(vec![Scope {
                    name: "Local".into(),
                    variables_reference: 2,
                    expensive: false,
                }]),
            },
            cx,
        );
        assert!(
            view.debug_commands()
                .contains(&DebugCommand::InlineVariables {
                    ticket,
                    scope: 0,
                    reference: 2,
                })
        );
        view.debug_reply(
            DebugReply::InlineVariables {
                ticket,
                scope: 0,
                result: Ok(vec![Variable {
                    name: "count".into(),
                    value: "1".into(),
                    type_name: None,
                    variables_reference: 0,
                }]),
            },
            cx,
        );
        view.debug.controller.inline_values.publish(path.clone(), 0);
        view.debug_reply(
            DebugReply::Control {
                ticket,
                thread: 7,
                action: DebugAction::StepInto,
                result: Ok(()),
            },
            cx,
        );
    });
    cx.executor().advance_clock(Duration::from_millis(249));
    cx.run_until_parked();
    assert!(view.read_with(cx, |view, _| {
        view.debug.controller.inline_values.shown().is_some()
    }));
    cx.executor().advance_clock(Duration::from_millis(1));
    cx.run_until_parked();
    assert!(view.read_with(cx, |view, _| {
        view.debug.controller.inline_values.shown().is_none()
    }));
}

use futures::FutureExt;
use gpui::{TestAppContext, VisualTestContext};
use serde_json::{Value, json};
use std::{
    ffi::OsStr,
    fs,
    io::{Read, Write},
    os::{
        fd::AsRawFd,
        unix::{net::UnixListener, process::CommandExt},
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
use tempest_dap::{
    AttachConfig, EndReason, JS_DEBUG_ENV, Session, SessionEvent, SessionId,
    protocol::SourceBreakpoint,
};
use tempest_project::TrustStore;

use crate::{
    debug_tests::{browser_config, launch, node_fixture, select_browser, stopped},
    foundation::Foundation,
    project_switch::{EXIT_LIMIT, bounded_exit},
    run_tests::Fixture,
    state::{
        actions::ActionId,
        debug::{DebugAction, DebugCommand, DebugReply, LaunchKind, Phase},
        debug_console::RowView,
        theme::Appearance,
    },
    theme_adapter::ThemeAdapter,
};

const HOST: &str = "127.0.0.1";
const PORT: u16 = 9330;
const READY_TIMEOUT: Duration = Duration::from_secs(10);

fn start_attach(fixture: &Fixture, cx: &mut TestAppContext, port: u16) -> Result<(), &'static str> {
    start_attach_to(fixture, cx, HOST, port)
}

fn start_attach_to(
    fixture: &Fixture,
    cx: &mut TestAppContext,
    host: &str,
    port: u16,
) -> Result<(), &'static str> {
    let view = fixture.view(cx);
    fixture
        .window
        .update(cx, |_, window, cx| {
            view.update(cx, |view, cx| {
                view.start_attach(host.into(), port, window, cx)
            })
        })
        .unwrap()
}

#[gpui::test]
fn start_attach_sends_a_launch_command_with_the_attach_target_and_current_breakpoints(
    cx: &mut TestAppContext,
) {
    let fixture = node_fixture(cx, true);
    let view = fixture.view(cx);
    view.update(cx, |view, cx| view.toggle_breakpoint_at(1, cx));
    start_attach(&fixture, cx, PORT).unwrap();
    view.read_with(cx, |view, _| {
        let [DebugCommand::Launch(request)] = view.debug_commands() else {
            panic!(
                "expected one attach request, got {:?}",
                view.debug_commands()
            );
        };
        assert_eq!(request.name, "Attach 127.0.0.1:9330");
        assert_eq!(request.root, fixture.project);
        assert_eq!(request.cwd, fixture.project);
        assert!(request.args.is_empty());
        assert_eq!(
            request.target,
            LaunchKind::Attach {
                host: HOST.into(),
                port: PORT
            }
        );
        assert_eq!(
            request.breakpoints,
            [(
                fixture.project.join("app.js"),
                vec![SourceBreakpoint::line(2)]
            )]
        );
    });
}

#[gpui::test]
fn start_attach_is_refused_in_an_untrusted_folder(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, false);
    assert_eq!(
        start_attach(&fixture, cx, PORT),
        Err(crate::npm_scripts::TRUST_NOTICE)
    );
    fixture.view(cx).read_with(cx, |view, _| {
        assert!(view.debug_commands().is_empty());
        assert_eq!(view.debug.controller.phase, Phase::Idle);
    });
}

#[gpui::test]
fn start_attach_is_refused_while_a_session_is_live(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    crate::debug_tests::launch(&fixture, cx);
    assert_eq!(
        start_attach(&fixture, cx, PORT),
        Err("A debug session is already active")
    );
    fixture.view(cx).read_with(cx, |view, _| {
        assert_eq!(view.debug_commands().len(), 1);
        assert!(!view.debug.controller.attached());
    });
}

#[gpui::test]
fn an_attach_without_threads_shows_the_connecting_placeholder(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    start_attach(&fixture, cx, PORT).unwrap();
    fixture.view(cx).update(cx, |view, cx| {
        view.debug_reply(DebugReply::Started, cx);
        assert_eq!(view.debug.controller.phase, Phase::Running);
        assert_eq!(
            view.console_input_placeholder(),
            "Connecting to 127.0.0.1:9330…"
        );
        assert!(view.debug.controller.console_submit("x").is_empty());
    });
}

const ATTACH_BUTTONS: &[(&str, ActionId, DebugAction)] = &[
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
    ("debug-detach", ActionId::DebugDetach, DebugAction::Detach),
];

fn click_control(visual: &mut VisualTestContext, selector: &'static str) {
    let at = visual.debug_bounds(selector).expect(selector).center();
    visual.simulate_mouse_down(at, gpui::MouseButton::Left, gpui::Modifiers::default());
    visual.simulate_mouse_up(at, gpui::MouseButton::Left, gpui::Modifiers::default());
    visual.run_until_parked();
}

#[gpui::test]
fn an_attach_session_shows_detach_and_no_stop(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    start_attach(&fixture, cx, PORT).unwrap();
    fixture.view(cx).update(cx, stopped);
    cx.run_until_parked();
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    assert!(visual.debug_bounds("debug-detach").is_some());
    assert!(visual.debug_bounds("debug-stop").is_none());
}

#[gpui::test]
fn a_launch_session_shows_stop_and_no_detach(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    launch(&fixture, cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    assert!(visual.debug_bounds("debug-stop").is_some());
    assert!(visual.debug_bounds("debug-detach").is_none());
}

#[gpui::test]
fn the_detach_control_swaps_in_from_starting(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let window = fixture.window.into();
    cx.simulate_keystrokes(window, "cmd-5");
    let stop = VisualTestContext::from_window(window, cx)
        .debug_bounds("debug-stop")
        .expect("idle Stop control");
    start_attach(&fixture, cx, PORT).unwrap();
    cx.run_until_parked();
    let context = fixture.view(cx).read_with(cx, |view, _| {
        assert_eq!(view.debug.controller.phase, Phase::Starting);
        view.action_context()
    });
    assert!(context.debug_attached);
    assert!(ActionId::DebugDetach.spec().enabled(&context, true));
    let mut visual = VisualTestContext::from_window(window, cx);
    assert!(visual.debug_bounds("debug-stop").is_none());
    let detach = visual
        .debug_bounds("debug-detach")
        .expect("starting Detach control");
    assert_eq!(detach.origin, stop.origin);
    assert_eq!(detach.size.height, stop.size.height);
}

#[gpui::test]
fn attach_toolbar_buttons_follow_the_session_phase(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    start_attach(&fixture, cx, PORT).unwrap();
    cx.run_until_parked();
    let view = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    let assert_controls = |visual: &mut VisualTestContext, enabled: &[DebugAction]| {
        let context = view.read_with(visual, |view, _| view.action_context());
        for &(selector, id, action) in ATTACH_BUTTONS {
            assert!(visual.debug_bounds(selector).is_some(), "{selector}");
            assert_eq!(
                id.spec().enabled(&context, true),
                enabled.contains(&action),
                "{action:?}"
            );
            if !enabled.contains(&action) {
                let before = view.read_with(visual, |view, _| view.debug_commands().len());
                click_control(visual, selector);
                assert_eq!(
                    view.read_with(visual, |view, _| view.debug_commands().len()),
                    before
                );
            }
        }
    };
    assert_controls(&mut visual, &[DebugAction::Restart, DebugAction::Detach]);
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
        &[
            DebugAction::Pause,
            DebugAction::Restart,
            DebugAction::Detach,
        ],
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
            DebugAction::Detach,
        ],
    );
}

#[gpui::test]
fn the_detach_control_sends_detach(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    start_attach(&fixture, cx, PORT).unwrap();
    cx.run_until_parked();
    let view = fixture.view(cx);
    let before = view.read_with(cx, |view, _| view.debug_commands().len());
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    click_control(&mut visual, "debug-detach");
    view.read_with(&visual, |view, _| {
        assert_eq!(view.debug_commands()[before..], [DebugCommand::Detach]);
        assert_eq!(view.debug.controller.phase, Phase::Ending);
        assert!(
            !ActionId::DebugDetach
                .spec()
                .enabled(&view.action_context(), true)
        );
    });
}

#[gpui::test]
fn the_palette_stop_command_detaches_an_attach_session(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    start_attach(&fixture, cx, PORT).unwrap();
    cx.run_until_parked();
    let view = fixture.view(cx);
    let before = view.read_with(cx, |view, _| view.debug_commands().len());
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    visual.simulate_keystrokes("cmd-shift-p");
    visual.simulate_input("Stop Debugging");
    visual.simulate_keystrokes("enter");
    visual.update(|window, cx| window.simulate_next_frame(cx));
    visual.run_until_parked();
    view.read_with(&visual, |view, _| {
        assert_eq!(view.debug_commands()[before..], [DebugCommand::Detach]);
    });
}

#[gpui::test]
fn the_detach_control_paints_in_both_themes(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    start_attach(&fixture, cx, PORT).unwrap();
    let view = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    for appearance in [Appearance::Dark, Appearance::Light] {
        visual.update(|window, cx| {
            cx.set_global(ThemeAdapter::new(appearance));
            window.refresh();
            window.draw(cx).clear(cx);
        });
        let bounds = visual.debug_bounds("debug-detach").expect("Detach control");
        let toolbar = visual.debug_bounds("debug-toolbar").expect("debug toolbar");
        assert!(toolbar.contains(&bounds.center()));
        view.read_with(&visual, |view, _| {
            assert_eq!(
                view.tooltips.content_for("debug-detach").unwrap().lines(),
                ["Detach — the process keeps running"]
            );
        });
    }
}

const ADAPTER: &str = r#"
const fs = require('node:fs');
const net = require('node:net');
let seq = 0;
const server = net.createServer(socket => {
  function frame(message) {
    const body = JSON.stringify({seq: ++seq, ...message});
    return 'Content-Length: ' + Buffer.byteLength(body) + '\r\n\r\n' + body;
  }
  const send = message => socket.write(frame(message));
  /* setup */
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
      if (request.type !== 'request') continue;
      /* request */
      if (request.command === 'attach') {
        fs.writeFileSync('adapter.pid', String(process.pid));
        fs.writeFileSync('attach.json', JSON.stringify(request.arguments));
        if (fs.existsSync('hold-attach')) {
          send({type: 'event', event: 'output', body: {output: 'attach held'}});
          continue;
        }
      }
      if (request.command === 'setBreakpoints' && fs.existsSync('hold-breakpoints')) {
        send({type: 'event', event: 'output', body: {output: 'setBreakpoints held'}});
        continue;
      }
      if (request.command === 'terminate' || request.command === 'disconnect') {
        if (request.command === 'terminate') {
          fs.writeFileSync('terminate-seen', '');
        } else {
          fs.writeFileSync('disconnect.json', JSON.stringify(request.arguments));
        }
        if ((request.command === 'terminate' || request.arguments.terminateDebuggee) &&
            fs.existsSync('target.pid')) {
          process.kill(Number(fs.readFileSync('target.pid', 'utf8')), 'SIGKILL');
          fs.writeFileSync('target-killed', '');
        }
      }
      send({
        type: 'response', request_seq: request.seq, success: true,
        command: request.command, body: {}
      });
      if (request.command === 'attach') {
        send({type: 'event', event: 'thread', body: {threadId: 1, reason: 'started'}});
        send({type: 'event', event: 'output', body: {output: 'attach received'}});
      }
    }
  });
});
server.listen(process.argv[2], () => {
  if (fs.existsSync('ready.sock')) {
    net.createConnection('ready.sock', function () { this.end(String(process.pid) + '\n'); });
  } else {
    console.log('Debug server listening at ' + process.argv[2]);
  }
});
"#;

fn write_adapter(project: &Path, source: &str) -> PathBuf {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let node = tempest_process::find_executable(OsStr::new("node"), &path)
        .expect("Node is required by the fake DAP adapter");
    let adapter = project.join("fake-adapter");
    fs::create_dir_all(adapter.join("src")).unwrap();
    fs::write(adapter.join("src/dapDebugServer.js"), source).unwrap();
    std::os::unix::fs::symlink(node, adapter.join("node")).unwrap();
    adapter
}

fn install_adapter(fixture: &Fixture, cx: &mut TestAppContext, source: &str) {
    let adapter = write_adapter(&fixture.project, source);
    fixture.view(cx).update(cx, |view, _| {
        view.debug.spawn_worker = true;
        view.debug.adapter_env = Some(adapter.clone().into());
        view.run_environment = Some(adapter.into());
    });
}

fn read_json(root: &Path, name: &str) -> Value {
    let path = root.join(name);
    let data = fs::read(&path).unwrap_or_else(|error| panic!("could not read {name}: {error}"));
    serde_json::from_slice(&data).unwrap()
}

fn wait_for_output(fixture: &Fixture, cx: &mut TestAppContext, message: &str) {
    Foundation::debug_wait_for(
        &fixture.view(cx),
        cx,
        |debug| {
            debug.phase == Phase::Running
                && debug
                    .state
                    .session(SessionId::ROOT)
                    .is_some_and(|root| root.output.iter().any(|entry| entry.text == message))
        },
        READY_TIMEOUT,
    );
}

fn start_console_adapter(cx: &mut TestAppContext, request: &str) -> (Fixture, Adapter) {
    let fixture = node_fixture(cx, true);
    let script = ADAPTER
        .replace(
            "/* setup */",
            "const evaluated = request => frame({type: 'response', request_seq: request.seq,
              success: true, command: 'evaluate', body: {result: request.arguments.expression,
              variablesReference: 0}}); let firstEvaluation;",
        )
        .replace("/* request */", request);
    install_adapter(&fixture, cx, &script);
    start_attach(&fixture, cx, PORT).unwrap();
    wait_for_output(&fixture, cx, "attach received");
    let adapter = Adapter::pid(&fixture.project);
    (fixture, adapter)
}

fn submit_console(fixture: &Fixture, expressions: &[&str], cx: &mut TestAppContext) {
    fixture.view(cx).update(cx, |view, cx| {
        for expression in expressions {
            let commands = view.debug.controller.console_submit(expression);
            assert!(matches!(
                commands.as_slice(),
                [DebugCommand::ConsoleEvaluate { .. }]
            ));
            view.send_debug_commands(commands, cx);
        }
    });
}

#[gpui::test]
fn console_evaluate_posts_a_result_after_all_preceding_output(cx: &mut TestAppContext) {
    let (fixture, adapter) = start_console_adapter(
        cx,
        r#"
      if (request.command === 'evaluate') {
        const frames = Array.from({length: 2000}, (_, i) => frame({
          type: 'event', event: 'output', body: {category: 'stdout', output: 'log ' + i + '\n'}
        }));
        frames.push(evaluated(request));
        socket.write(frames.join(''));
        continue;
      }
    "#,
    );
    submit_console(&fixture, &["42"], cx);
    let view = fixture.view(cx);
    Foundation::debug_wait_for(
        &view,
        cx,
        |debug| {
            let rows = || (0..debug.console().len()).filter_map(|index| debug.console_row(index));
            rows().any(|row| matches!(row, RowView::Value { value: "42", .. }))
                && rows().any(|row| matches!(row, RowView::Text { text, .. } if text == "log 1999"))
        },
        READY_TIMEOUT,
    );
    view.read_with(cx, |view, _| {
        let debug = &view.debug.controller;
        let mut log_index = 0;
        for index in 0..debug.console().len() {
            match debug.console_row(index).unwrap() {
                RowView::Text { text, .. } if text.starts_with("log ") => {
                    assert_eq!(text, format!("log {log_index}"));
                    log_index += 1;
                }
                RowView::Value { value: "42", .. } => {
                    assert_eq!(log_index, 2000, "result overtook adapter output");
                    assert_eq!(index + 1, debug.console().len());
                }
                _ => {}
            }
        }
    });
    let started = stop_stub(&fixture, cx);
    adapter.assert_reaped(started);
}

#[gpui::test]
fn console_evaluate_posts_results_in_adapter_reply_order(cx: &mut TestAppContext) {
    let (fixture, adapter) = start_console_adapter(
        cx,
        r#"
      if (request.command === 'evaluate') {
        if (!firstEvaluation) {
          firstEvaluation = request;
        } else {
          socket.write(evaluated(request) + evaluated(firstEvaluation));
        }
        continue;
      }
    "#,
    );
    submit_console(&fixture, &["submitted first", "submitted second"], cx);
    let results = |debug: &crate::state::debug::DebugController| {
        (0..debug.console().len())
            .filter_map(|index| match debug.console_row(index) {
                Some(RowView::Value { value, .. }) => Some(value.to_owned()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let view = fixture.view(cx);
    Foundation::debug_wait_for(&view, cx, |debug| results(debug).len() == 2, READY_TIMEOUT);
    assert_eq!(
        view.read_with(cx, |view, _| results(&view.debug.controller)),
        ["submitted second", "submitted first"],
        "results diverged from wire order"
    );
    let started = stop_stub(&fixture, cx);
    adapter.assert_reaped(started);
}

#[gpui::test]
fn an_attach_session_sends_the_attach_request_with_address_and_port(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    install_adapter(&fixture, cx, ADAPTER);
    start_attach(&fixture, cx, PORT).unwrap();
    wait_for_output(&fixture, cx, "attach received");
    let request = read_json(&fixture.project, "attach.json");
    assert_eq!(request["type"], "pwa-node");
    assert_eq!(request["request"], "attach");
    assert_eq!(request["address"], HOST);
    assert_eq!(request["port"], json!(PORT));
    let view = fixture.view(cx);
    view.update(cx, |view, _| view.debug_act(DebugAction::Stop));
    Foundation::debug_wait_for(
        &view,
        cx,
        |debug| debug.phase == Phase::Idle && debug.state.ended == Some(EndReason::Disconnected),
        READY_TIMEOUT,
    );
}

#[gpui::test]
fn an_ipv6_attach_session_sends_a_bracketed_address(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    install_adapter(&fixture, cx, ADAPTER);
    start_attach_to(&fixture, cx, "::1", PORT).unwrap();
    wait_for_output(&fixture, cx, "attach received");
    let adapter = Adapter::pid(&fixture.project);
    let request = read_json(&fixture.project, "attach.json");
    assert_eq!(request["type"], "pwa-node");
    assert_eq!(request["request"], "attach");
    assert_eq!(request["address"], "[::1]");
    assert_eq!(request["port"], json!(PORT));
    let started = stop_stub(&fixture, cx);
    adapter.assert_reaped(started);
}

struct Target(Child);

impl Target {
    fn stub(root: &Path) -> Self {
        let child = Self(
            Command::new("/bin/sleep")
                .arg("60")
                .process_group(0)
                .spawn()
                .unwrap(),
        );
        fs::write(root.join("target.pid"), child.0.id().to_string()).unwrap();
        child
    }

    fn assert_survived(&mut self) {
        assert!(
            self.0.try_wait().unwrap().is_none(),
            "attached target did not survive"
        );
    }
}

impl Drop for Target {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Adapter(libc::pid_t);

impl Adapter {
    fn pid(root: &Path) -> Self {
        let pid = fs::read_to_string(root.join("adapter.pid"))
            .unwrap()
            .parse()
            .unwrap();
        assert!(pid > 1);
        Self(pid)
    }

    fn assert_reaped(mut self, started: Instant) {
        // The OS can still report a zombie until the process waiter reaps it.
        // Observe child ownership without consuming the waiter's exit status.
        loop {
            let mut status = std::mem::MaybeUninit::<libc::siginfo_t>::uninit();
            let result = unsafe {
                libc::waitid(
                    libc::P_PID,
                    self.0 as libc::id_t,
                    status.as_mut_ptr(),
                    libc::WEXITED | libc::WNOWAIT | libc::WNOHANG,
                )
            };
            if result == -1 {
                let error = std::io::Error::last_os_error();
                if error.raw_os_error() == Some(libc::ECHILD) {
                    break;
                }
                assert_eq!(error.kind(), std::io::ErrorKind::Interrupted, "{error}");
            }
            assert!(
                started.elapsed() < EXIT_LIMIT,
                "adapter {} was not reaped",
                self.0
            );
            std::thread::yield_now();
        }
        assert_eq!(
            unsafe { libc::kill(-self.0, 0) },
            -1,
            "adapter group {} survived",
            self.0
        );
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ESRCH)
        );
        assert!(started.elapsed() < EXIT_LIMIT);
        self.0 = 0;
    }
}

impl Drop for Adapter {
    fn drop(&mut self) {
        if self.0 > 1 {
            unsafe { libc::kill(-self.0, libc::SIGKILL) };
        }
    }
}

fn assert_rejected_start_reaps_adapter(cx: &mut TestAppContext, rejected: &str) {
    let fixture = node_fixture(cx, true);
    let mut target = Target::stub(&fixture.project);
    let script = format!("process.on('SIGTERM', () => {{}});\n{ADAPTER}").replace(
        "/* request */",
        &format!(
            r#"
      if (request.command === '{rejected}') {{
        fs.writeFileSync('adapter.pid', String(process.pid));
        send({{type: 'response', request_seq: request.seq, command: request.command,
              success: false, message: 'rejected by stub adapter'}});
        continue;
      }}
            "#
        ),
    );
    install_adapter(&fixture, cx, &script);
    start_attach(&fixture, cx, PORT).unwrap();
    let view = fixture.view(cx);
    Foundation::debug_wait_for(
        &view,
        cx,
        |debug| {
            debug.phase == Phase::Idle
                && debug
                    .failure
                    .as_deref()
                    .is_some_and(|message| message.contains("rejected by stub adapter"))
        },
        READY_TIMEOUT,
    );
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    assert!(visual.debug_bounds("debug-status").is_some());
    let mut adapter = Adapter::pid(&fixture.project);
    if let Some(exit) = view.update(cx, |view, _| view.shutdown_debug()) {
        futures::executor::block_on(exit);
    }
    target.assert_survived();
    assert_eq!(
        unsafe { libc::kill(-adapter.0, 0) },
        -1,
        "adapter process group {} survived Cmd-Q after rejected {rejected}",
        adapter.0
    );
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::ESRCH)
    );
    adapter.0 = 0;
}

#[gpui::test]
fn rejected_attach_start_reaps_the_adapter_before_quit(cx: &mut TestAppContext) {
    assert_rejected_start_reaps_adapter(cx, "attach");
}

#[gpui::test]
fn rejected_initialize_start_reaps_the_adapter_before_quit(cx: &mut TestAppContext) {
    assert_rejected_start_reaps_adapter(cx, "initialize");
}

#[gpui::test]
fn attach_eof_before_the_reply_reaps_the_adapter_before_quit(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let mut target = Target::stub(&fixture.project);
    let script = format!("process.on('SIGTERM', () => {{}});\n{ADAPTER}").replace(
        "/* request */",
        r#"
      if (request.command === 'attach') {
        fs.writeFileSync('adapter.pid', String(process.pid));
        socket.destroy();
        return;
      }
        "#,
    );
    install_adapter(&fixture, cx, &script);
    start_attach(&fixture, cx, PORT).unwrap();
    let view = fixture.view(cx);
    Foundation::debug_wait_for(
        &view,
        cx,
        |debug| {
            debug.phase == Phase::Idle && debug.state.ended == Some(EndReason::ConnectionClosed)
        },
        READY_TIMEOUT,
    );
    let mut adapter = Adapter::pid(&fixture.project);
    let exit = view.update(cx, |view, _| view.shutdown_debug());
    let exit_present = exit.is_some();
    if let Some(exit) = exit {
        futures::executor::block_on(exit);
    }
    target.assert_survived();
    assert_eq!(
        unsafe { libc::kill(-adapter.0, 0) },
        -1,
        "adapter process group {} survived Cmd-Q after attach EOF (exit future present: {exit_present})",
        adapter.0
    );
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::ESRCH)
    );
    adapter.0 = 0;
}

fn start_stub(cx: &mut TestAppContext, hold: Option<&str>) -> (Fixture, Target, Adapter) {
    let fixture = node_fixture(cx, true);
    let target = Target::stub(&fixture.project);
    if let Some(marker) = hold {
        fs::write(fixture.project.join(marker), "").unwrap();
    }
    install_adapter(&fixture, cx, ADAPTER);
    start_attach(&fixture, cx, PORT).unwrap();
    let ready = if hold == Some("hold-attach") {
        "attach held"
    } else {
        "attach received"
    };
    wait_for_output(&fixture, cx, ready);
    let adapter = Adapter::pid(&fixture.project);
    assert_eq!(unsafe { libc::getpgid(adapter.0) }, adapter.0);
    assert_eq!(
        unsafe { libc::getpgid(target.0.id() as libc::pid_t) },
        target.0.id() as libc::pid_t
    );
    assert_ne!(
        target.0.id() as libc::pid_t,
        adapter.0,
        "target shares the adapter's group"
    );
    (fixture, target, adapter)
}

fn assert_detached(root: &Path, target: &mut Target, adapter: Adapter, started: Instant) {
    // The stub reports successful delivery of SIGKILL before replying. Reap it
    // here if that happened so the survival assertion cannot race the signal.
    if root.join("target-killed").exists() {
        target.0.wait().unwrap();
    }
    target.assert_survived();
    assert_eq!(
        read_json(root, "disconnect.json"),
        json!({"terminateDebuggee": false})
    );
    assert!(
        !root.join("terminate-seen").exists(),
        "adapter received terminate"
    );
    adapter.assert_reaped(started);
}

fn wait_for_end(view: &gpui::Entity<Foundation>, cx: &mut TestAppContext) {
    Foundation::debug_wait_for(
        view,
        cx,
        |debug| debug.phase == Phase::Idle && debug.state.ended == Some(EndReason::Disconnected),
        EXIT_LIMIT,
    );
}

fn stop_stub(fixture: &Fixture, cx: &mut TestAppContext) -> Instant {
    let view = fixture.view(cx);
    let started = Instant::now();
    cx.dispatch_action(fixture.window.into(), crate::actions::DebugStop);
    wait_for_end(&view, cx);
    started
}

#[gpui::test]
fn stop_on_an_attach_session_detaches_and_the_target_survives(cx: &mut TestAppContext) {
    let (fixture, mut target, adapter) = start_stub(cx, None);
    let started = stop_stub(&fixture, cx);
    assert_detached(&fixture.project, &mut target, adapter, started);
}

#[gpui::test]
fn restart_on_an_attach_session_detaches_then_reattaches_the_same_target(cx: &mut TestAppContext) {
    let (fixture, mut target, adapter) = start_stub(cx, None);
    let view = fixture.view(cx);
    let (exit, launch) = view.read_with(cx, |view, _| {
        (
            view.debug_exit_for_test(),
            view.debug.controller.launch_id(),
        )
    });
    let request = read_json(&fixture.project, "attach.json");

    let started = Instant::now();
    view.update(cx, |view, _| view.debug_act(DebugAction::Restart));
    futures::executor::block_on(bounded_exit(exit.clone().boxed()));
    assert!(
        exit.now_or_never().is_some(),
        "first worker survived restart"
    );
    assert!(started.elapsed() < EXIT_LIMIT);
    assert_detached(&fixture.project, &mut target, adapter, started);
    fs::remove_file(fixture.project.join("disconnect.json")).unwrap();

    wait_for_output(&fixture, cx, "attach received");
    view.read_with(cx, |view, _| {
        assert_eq!(view.debug.controller.launch_id(), launch + 1);
        assert!(view.debug.controller.attached());
    });
    assert_eq!(read_json(&fixture.project, "attach.json"), request);
    let adapter = Adapter::pid(&fixture.project);
    let started = stop_stub(&fixture, cx);
    assert_detached(&fixture.project, &mut target, adapter, started);
}

#[gpui::test]
fn quitting_with_an_attach_session_detaches_and_the_target_survives(cx: &mut TestAppContext) {
    let (fixture, mut target, adapter) = start_stub(cx, None);
    let exit = fixture
        .view(cx)
        .read_with(cx, |view, _| view.debug_exit_for_test());
    let started = Instant::now();
    cx.quit();
    assert!(exit.now_or_never().is_some(), "debug worker survived quit");
    assert!(started.elapsed() < EXIT_LIMIT);
    assert_detached(&fixture.project, &mut target, adapter, started);
}

#[gpui::test]
fn closing_the_project_with_an_attach_session_detaches_and_the_target_survives(
    cx: &mut TestAppContext,
) {
    let (fixture, mut target, adapter) = start_stub(cx, None);
    let view = fixture.view(cx);
    let exit = view.read_with(cx, |view, _| view.debug_exit_for_test());
    let started = Instant::now();
    cx.dispatch_action(fixture.window.into(), crate::actions::CloseProject);
    futures::executor::block_on(bounded_exit(exit.clone().boxed()));
    assert!(
        exit.now_or_never().is_some(),
        "debug worker survived project close"
    );
    assert!(started.elapsed() < EXIT_LIMIT);
    cx.run_until_parked();
    assert!(
        fixture
            .view(cx)
            .read_with(cx, |view, _| view.welcome_visible())
    );
    assert_detached(&fixture.project, &mut target, adapter, started);
}

#[gpui::test]
fn cmd_q_with_an_attach_session_detaches_and_the_target_survives(cx: &mut TestAppContext) {
    let (fixture, mut target, adapter) = start_stub(cx, None);
    let view = fixture.view(cx);
    let exit = view.read_with(cx, |view, _| view.debug_exit_for_test());
    let started = Instant::now();
    cx.simulate_keystrokes(fixture.window.into(), "cmd-q");
    assert!(
        view.read_with(cx, |view, _| view.quit_started),
        "Cmd-Q did not start quitting"
    );
    futures::executor::block_on(bounded_exit(exit.clone().boxed()));
    assert!(exit.now_or_never().is_some(), "debug worker survived Cmd-Q");
    assert!(started.elapsed() < EXIT_LIMIT);
    assert_detached(&fixture.project, &mut target, adapter, started);
}

#[gpui::test]
fn switching_to_another_project_with_an_attach_session_detaches_and_the_target_survives(
    cx: &mut TestAppContext,
) {
    let (fixture, mut target, adapter) = start_stub(cx, None);
    let exit = fixture
        .view(cx)
        .read_with(cx, |view, _| view.debug_exit_for_test());
    let started = Instant::now();
    cx.update(|app| {
        app.dispatch_action(&crate::project_switch::OpenRecentProject {
            path: fixture.next.clone(),
        });
    });
    futures::executor::block_on(bounded_exit(exit.clone().boxed()));
    assert!(
        exit.now_or_never().is_some(),
        "debug worker survived the project switch"
    );
    assert!(started.elapsed() < EXIT_LIMIT);
    cx.run_until_parked();
    assert_eq!(
        fixture
            .view(cx)
            .read_with(cx, |view, _| view.project_root.clone()),
        Some(fixture.next.clone())
    );
    assert_detached(&fixture.project, &mut target, adapter, started);
}

const SPAWN_BROWSER: &str = r#"
      if (request.command === 'launch') {
        const {spawn} = require('node:child_process');
        const {join} = require('node:path');
        const {runtimeExecutable, userDataDir} = request.arguments;
        const browser = spawn('/bin/sh', ['-c', 'trap "" TERM; exec "$1" 600', 'browser',
            runtimeExecutable], {detached: true, stdio: 'ignore'});
        browser.unref();
        fs.symlinkSync('fixture-host-' + browser.pid, join(userDataDir, 'SingletonLock'));
        fs.writeFileSync('browser.json', JSON.stringify({pid: browser.pid, profile: userDataDir}));
        fs.writeFileSync('adapter.pid', String(process.pid));
        send({type: 'event', event: 'thread', body: {threadId: 1, reason: 'started'}});
        send({type: 'event', event: 'output', body: {output: 'browser launched'}});
      }
"#;

struct BrowserProcess {
    pid: libc::pid_t,
    profile: PathBuf,
}

impl BrowserProcess {
    fn assert_reaped(mut self) {
        let deadline = Instant::now() + EXIT_LIMIT;
        while unsafe { libc::kill(self.pid, 0) } == 0 {
            assert!(
                Instant::now() < deadline,
                "browser {} was not reaped",
                self.pid
            );
            std::thread::yield_now();
        }
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ESRCH)
        );
        self.pid = 0;
        assert!(!self.profile.exists(), "browser profile survived exit");
    }
}

impl Drop for BrowserProcess {
    fn drop(&mut self) {
        if self.pid > 1 {
            unsafe { libc::kill(self.pid, libc::SIGKILL) };
            let _ = fs::remove_dir_all(&self.profile);
        }
    }
}

fn start_browser_stub(cx: &mut TestAppContext) -> (Fixture, BrowserProcess, Adapter) {
    let fixture = node_fixture(cx, true);
    select_browser(&fixture, cx, browser_config(&fixture));
    install_adapter(
        &fixture,
        cx,
        &ADAPTER.replace("/* request */", SPAWN_BROWSER),
    );
    fixture.view(cx).update(cx, |view, _| {
        view.debug.browser_paths = Some([Some("/bin/sleep".into()), None]);
    });
    launch(&fixture, cx);
    wait_for_output(&fixture, cx, "browser launched");
    let request = read_json(&fixture.project, "browser.json");
    let pid = libc::pid_t::try_from(request["pid"].as_i64().unwrap()).unwrap();
    assert!(pid > 1);
    let browser = BrowserProcess {
        pid,
        profile: request["profile"].as_str().unwrap().into(),
    };
    let adapter = Adapter::pid(&fixture.project);
    assert_eq!(unsafe { libc::kill(pid, 0) }, 0, "fake browser never ran");
    assert_eq!(
        unsafe { libc::getpgid(pid) },
        pid,
        "fake browser is not detached"
    );
    assert_ne!(pid, adapter.0);
    assert!(browser.profile.join("SingletonLock").is_symlink());
    (fixture, browser, adapter)
}

#[gpui::test]
fn stopping_a_browser_session_reaps_the_browser_and_removes_its_profile(cx: &mut TestAppContext) {
    let (fixture, browser, adapter) = start_browser_stub(cx);
    let view = fixture.view(cx);
    let exit = view.read_with(cx, |view, _| view.debug_exit_for_test());
    let started = stop_stub(&fixture, cx);
    futures::executor::block_on(bounded_exit(exit.clone().boxed()));
    assert!(
        exit.now_or_never().is_some(),
        "browser debug worker survived Stop"
    );
    browser.assert_reaped();
    adapter.assert_reaped(started);
}

#[gpui::test]
fn stopping_a_browser_session_does_not_block_the_caller(cx: &mut TestAppContext) {
    let (fixture, browser, adapter) = start_browser_stub(cx);
    let view = fixture.view(cx);
    let exit = view.read_with(cx, |view, _| view.debug_exit_for_test());
    let started = Instant::now();
    view.update(cx, |view, _| view.debug_act(DebugAction::Stop));
    assert!(
        started.elapsed() < Duration::from_millis(500),
        "Stop blocked the caller for {:?}",
        started.elapsed()
    );
    futures::executor::block_on(bounded_exit(exit.clone().boxed()));
    assert!(
        exit.now_or_never().is_some(),
        "browser debug worker survived Stop"
    );
    browser.assert_reaped();
    adapter.assert_reaped(started);
}

#[gpui::test]
fn switching_projects_reaps_the_browser_session(cx: &mut TestAppContext) {
    let (fixture, browser, adapter) = start_browser_stub(cx);
    let exit = fixture
        .view(cx)
        .read_with(cx, |view, _| view.debug_exit_for_test());
    let started = Instant::now();
    cx.update(|app| {
        app.dispatch_action(&crate::project_switch::OpenRecentProject {
            path: fixture.next.clone(),
        });
    });
    futures::executor::block_on(bounded_exit(exit.clone().boxed()));
    assert!(
        exit.now_or_never().is_some(),
        "browser debug worker survived the project switch"
    );
    browser.assert_reaped();
    adapter.assert_reaped(started);
    cx.run_until_parked();
    assert_eq!(
        fixture
            .view(cx)
            .read_with(cx, |view, _| view.project_root.clone()),
        Some(fixture.next.clone())
    );
}

#[gpui::test]
fn quitting_reaps_the_browser_session(cx: &mut TestAppContext) {
    let (fixture, browser, adapter) = start_browser_stub(cx);
    let exit = fixture
        .view(cx)
        .read_with(cx, |view, _| view.debug_exit_for_test());
    let started = Instant::now();
    // SIGTERM reaches the same App::quit hook from tempest's signal handler.
    cx.quit();
    assert!(
        exit.now_or_never().is_some(),
        "browser debug worker survived App Quit"
    );
    browser.assert_reaped();
    adapter.assert_reaped(started);
}

#[gpui::test]
fn detaching_an_attach_session_leaves_the_browser_running(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let mut browser = Target::stub(&fixture.project);
    let mut config = browser_config(&fixture);
    config.request = tempest_run::DebugRequest::Attach { port: PORT };
    select_browser(&fixture, cx, config);
    install_adapter(&fixture, cx, ADAPTER);
    launch(&fixture, cx);
    wait_for_output(&fixture, cx, "attach received");
    assert_eq!(
        read_json(&fixture.project, "attach.json")["type"],
        "pwa-chrome"
    );
    browser.assert_survived();
    let adapter = Adapter::pid(&fixture.project);
    let started = Instant::now();
    cx.dispatch_action(fixture.window.into(), crate::actions::DebugDetach);
    wait_for_end(&fixture.view(cx), cx);
    assert_detached(&fixture.project, &mut browser, adapter, started);
}

#[gpui::test]
fn a_refused_browser_attach_explains_how_to_start_chrome(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let mut config = browser_config(&fixture);
    config.request = tempest_run::DebugRequest::Attach { port: PORT };
    select_browser(&fixture, cx, config);
    install_adapter(
        &fixture,
        cx,
        &ADAPTER.replace(
            "/* request */",
            r#"
      if (request.command === 'attach') {
        send({type: 'response', request_seq: request.seq, command: request.command, success: false,
              message: 'connect ECONNREFUSED 127.0.0.1:9330'});
        continue;
      }
    "#,
        ),
    );
    launch(&fixture, cx);
    let view = fixture.view(cx);
    Foundation::debug_wait_for(&view, cx, |debug| debug.failure.is_some(), READY_TIMEOUT);
    view.read_with(cx, |view, _| {
        assert_eq!(
            view.debug.controller.failure.as_deref(),
            Some("No browser is listening on 127.0.0.1:9330. Start Chrome with --remote-debugging-port=9330 and a separate --user-data-dir.")
        );
    });
}

#[gpui::test]
fn detach_reaches_the_adapter_while_a_request_is_held(cx: &mut TestAppContext) {
    let (fixture, mut target, adapter) = start_stub(cx, Some("hold-breakpoints"));
    fixture.view(cx).update(cx, |view, cx| {
        view.toggle_breakpoint_at(1, cx);
        view.sync_debug_breakpoints(cx);
    });
    wait_for_output(&fixture, cx, "setBreakpoints held");
    let started = stop_stub(&fixture, cx);
    assert_detached(&fixture.project, &mut target, adapter, started);
}

#[gpui::test]
fn detach_while_the_attach_is_still_connecting_sends_disconnect(cx: &mut TestAppContext) {
    let (fixture, mut target, adapter) = start_stub(cx, Some("hold-attach"));
    fixture.view(cx).read_with(cx, |view, _| {
        assert_eq!(
            view.console_input_placeholder(),
            "Connecting to 127.0.0.1:9330…"
        );
    });
    let started = stop_stub(&fixture, cx);
    assert_detached(&fixture.project, &mut target, adapter, started);
}

fn wait_readable(reader: &impl AsRawFd, deadline: Instant) {
    let mut descriptor = libc::pollfd {
        fd: reader.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(!remaining.is_zero(), "timed out waiting for child I/O");
        let result = unsafe { libc::poll(&mut descriptor, 1, remaining.as_millis() as i32 + 1) };
        if result > 0 {
            return;
        }
        assert_eq!(result, -1, "timed out waiting for child I/O");
        let error = std::io::Error::last_os_error();
        assert_eq!(error.kind(), std::io::ErrorKind::Interrupted, "{error}");
    }
}

fn read_until<T>(reader: &mut (impl AsRawFd + Read), extract: impl Fn(&str) -> Option<T>) -> T {
    let deadline = Instant::now() + READY_TIMEOUT;
    let mut output = Vec::new();
    loop {
        wait_readable(reader, deadline);
        let mut bytes = [0; 4096];
        let count = reader.read(&mut bytes).unwrap();
        assert_ne!(
            count,
            0,
            "child closed output: {}",
            String::from_utf8_lossy(&output)
        );
        output.extend_from_slice(&bytes[..count]);
        if let Some(value) = extract(&String::from_utf8_lossy(&output)) {
            return value;
        }
    }
}

#[gpui::test]
fn stop_during_attach_startup_cancels_without_a_disconnect(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let readiness = fixture.project.join("ready.sock");
    let listener = UnixListener::bind(&readiness).unwrap();
    let mut target = Target::stub(&fixture.project);
    install_adapter(&fixture, cx, ADAPTER);
    start_attach(&fixture, cx, PORT).unwrap();
    wait_readable(&listener, Instant::now() + READY_TIMEOUT);
    let (mut stream, _) = listener.accept().unwrap();
    let pid = read_until(&mut stream, |text| {
        text.strip_suffix('\n').map(|text| text.parse().unwrap())
    });
    assert!(pid > 1);
    let adapter = Adapter(pid);
    fixture.view(cx).read_with(cx, |view, _| {
        assert_eq!(view.debug.controller.phase, Phase::Starting);
        assert!(view.debug.controller.attached());
    });

    let started = stop_stub(&fixture, cx);
    assert!(!fixture.project.join("disconnect.json").exists());
    assert!(!fixture.project.join("terminate-seen").exists());
    target.assert_survived();
    adapter.assert_reaped(started);
}

fn assert_end_session(detach: bool) {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let project = root.join("project");
    fs::create_dir(&project).unwrap();
    let mut trust = TrustStore::load(root.join("support"));
    trust.trust(&project).unwrap();
    let adapter = write_adapter(&project, ADAPTER);
    let js_debug = tempest_dap::locate(None, Some(adapter.as_os_str()), trust.directory()).unwrap();
    let (session, events) = Session::attach(
        &js_debug,
        AttachConfig {
            project_root: &project,
            host: HOST,
            port: PORT,
            path_env: adapter.as_os_str(),
            breakpoints: Vec::new(),
            exception_filters: Vec::new(),
        },
        &trust,
    )
    .unwrap();
    let deadline = Instant::now() + READY_TIMEOUT;
    loop {
        match events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap()
        {
            SessionEvent::Output { text, .. } if text == "attach received" => break,
            SessionEvent::Ended { reason } => panic!("adapter ended before attach: {reason:?}"),
            _ => {}
        }
    }
    let adapter = Adapter::pid(&project);
    let handle = session.shutdown_handle();
    let started = Instant::now();
    crate::debug::end_session(&handle, detach);
    loop {
        if let SessionEvent::Ended { reason } = events
            .recv_timeout(EXIT_LIMIT.saturating_sub(started.elapsed()))
            .unwrap()
        {
            assert_eq!(reason, EndReason::Disconnected);
            break;
        }
    }
    handle.wait_for_adapter(EXIT_LIMIT.saturating_sub(started.elapsed()));
    assert!(started.elapsed() < EXIT_LIMIT);
    adapter.assert_reaped(started);
    if detach {
        assert_eq!(
            read_json(&project, "disconnect.json"),
            json!({"terminateDebuggee": false})
        );
    } else {
        assert!(!project.join("disconnect.json").exists());
    }
    assert!(!project.join("terminate-seen").exists());
}

#[test]
fn end_session_with_detach_sends_disconnect_then_ends() {
    assert_end_session(true);
}

#[test]
fn end_session_without_detach_only_ends() {
    assert_end_session(false);
}

#[gpui::test]
fn real_js_debug_detach_leaves_the_node_process_running(cx: &mut TestAppContext) {
    let name = "real_js_debug_detach_leaves_the_node_process_running";
    let fixture = node_fixture(cx, true);
    let view = fixture.view(cx);
    let support = view.read_with(cx, |view, _| {
        view.folder_trust
            .as_ref()
            .unwrap()
            .store()
            .directory()
            .to_owned()
    });
    let adapter_env = std::env::var_os(JS_DEBUG_ENV);
    if let Err(error) = tempest_dap::locate(None, adapter_env.as_deref(), &support) {
        eprintln!("skipped: {name}: {error}");
        return;
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let Some(node) = tempest_process::find_executable(OsStr::new("node"), &path) else {
        eprintln!("skipped: {name}: node is unavailable on PATH");
        return;
    };

    let file = fixture.project.join("attach.js");
    fs::write(
        &file,
        "process.stdin.on('data', () => {\n  process.stdout.write('resumed\\n');\n});\n\
         process.stdout.write('ready\\n');\n",
    )
    .unwrap();
    let mut target = Target(
        Command::new(node)
            .arg("--inspect=127.0.0.1:0")
            .arg(&file)
            .current_dir(&fixture.project)
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let port = read_until(target.0.stderr.as_mut().unwrap(), |text| {
        let (_, address) = text.split_once("Debugger listening on ws://127.0.0.1:")?;
        let (port, _) = address.split_once('/')?;
        port.parse().ok()
    });
    read_until(target.0.stdout.as_mut().unwrap(), |text| {
        text.contains("ready\n").then_some(())
    });
    view.update(cx, |view, cx| view.open_document(file.clone(), cx));
    cx.run_until_parked();
    view.update(cx, |view, cx| {
        view.debug.spawn_worker = true;
        view.run_environment = Some(path);
        view.toggle_breakpoint_at(1, cx);
        assert_eq!(
            view.breakpoint_requests(),
            [(file.clone(), vec![SourceBreakpoint::line(2)])]
        );
    });
    start_attach(&fixture, cx, port).unwrap();
    let timeout = Duration::from_secs(30);
    Foundation::debug_wait_for(&view, cx, |debug| debug.can(DebugAction::Pause), timeout);
    target
        .0
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"run\n")
        .unwrap();
    Foundation::debug_wait_for(
        &view,
        cx,
        |debug| debug.phase == Phase::Stopped && debug.paused_location() == Some((file.clone(), 2)),
        timeout,
    );

    view.update(cx, |view, _| view.debug_act(DebugAction::Stop));
    wait_for_end(&view, cx);
    target.assert_survived();
    read_until(target.0.stdout.as_mut().unwrap(), |text| {
        text.contains("resumed\n").then_some(())
    });
    target.assert_survived();
}

use gpui::TestAppContext;
use serde_json::{Value, json};
use std::{ffi::OsStr, fs, path::Path, time::Duration};
use tempest_dap::{EndReason, SessionId, protocol::SourceBreakpoint};

use crate::{
    debug_tests::node_fixture,
    foundation::Foundation,
    run_tests::Fixture,
    state::debug::{DebugAction, DebugCommand, DebugReply, LaunchKind, Phase},
};

const HOST: &str = "127.0.0.1";
const PORT: u16 = 9330;
const READY_TIMEOUT: Duration = Duration::from_secs(10);

fn start_attach(fixture: &Fixture, cx: &mut TestAppContext, port: u16) -> Result<(), &'static str> {
    let view = fixture.view(cx);
    fixture
        .window
        .update(cx, |_, window, cx| {
            view.update(cx, |view, cx| {
                view.start_attach(HOST.into(), port, window, cx)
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

const ADAPTER: &str = r#"
const fs = require('node:fs');
const net = require('node:net');
let seq = 0;
const server = net.createServer(socket => {
  function send(message) {
    const body = JSON.stringify({seq: ++seq, ...message});
    socket.write('Content-Length: ' + Buffer.byteLength(body) + '\r\n\r\n' + body);
  }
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
      if (request.command === 'attach') {
        fs.writeFileSync('attach.json', JSON.stringify(request.arguments));
        send({type: 'event', event: 'output', body: {output: 'attach received'}});
      }
      send({
        type: 'response', request_seq: request.seq, success: true,
        command: request.command, body: {}
      });
    }
  });
});
server.listen(process.argv[2], () => console.log('Debug server listening at ' + process.argv[2]));
"#;

fn install_adapter(fixture: &Fixture, cx: &mut TestAppContext, source: &str) {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let node = tempest_process::find_executable(OsStr::new("node"), &path)
        .expect("Node is required by the fake DAP adapter");
    let adapter = fixture.project.join("fake-adapter");
    fs::create_dir_all(adapter.join("src")).unwrap();
    fs::write(adapter.join("src/dapDebugServer.js"), source).unwrap();
    std::os::unix::fs::symlink(node, adapter.join("node")).unwrap();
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

fn wait_for_attach(fixture: &Fixture, cx: &mut TestAppContext) {
    Foundation::debug_wait_for(
        &fixture.view(cx),
        cx,
        |debug| {
            debug.phase == Phase::Running
                && debug.state.session(SessionId::ROOT).is_some_and(|root| {
                    root.output
                        .iter()
                        .any(|entry| entry.text == "attach received")
                })
        },
        READY_TIMEOUT,
    );
}

#[gpui::test]
fn an_attach_session_sends_the_attach_request_with_address_and_port(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    install_adapter(&fixture, cx, ADAPTER);
    start_attach(&fixture, cx, PORT).unwrap();
    wait_for_attach(&fixture, cx);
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

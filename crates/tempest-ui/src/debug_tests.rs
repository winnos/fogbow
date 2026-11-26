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
use futures::FutureExt;
use gpui::{TestAppContext, VisualTestContext};
use std::{ffi::OsStr, fs, time::Duration};
use tempest_dap::{EndReason, JS_DEBUG_ENV, SessionEvent, SessionId};
use tempest_run::{RunConfiguration, Target};

const DEBUGGEE: &str = include_str!("../../../fixtures/node-debuggee/app.js");
const WORKER_TIMEOUT: Duration = Duration::from_secs(30);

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

fn launch(fixture: &Fixture, cx: &mut TestAppContext) {
    cx.simulate_keystrokes(fixture.window.into(), "shift-f9");
    cx.run_until_parked();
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
            [(fixture.project.join("app.js"), vec![2])]
        );
    });
}

#[gpui::test]
fn a_script_configuration_shows_debug_disabled_with_a_reason(cx: &mut TestAppContext) {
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
        assert!(
            !ActionId::DebugSelected
                .spec()
                .enabled(&view.action_context(), true)
        );
        assert_eq!(
            view.tooltips.content_for("toolbar-debug").unwrap().lines(),
            ["Debugging npm scripts is not available yet"]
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
    if let Err(error) = tempest_dap::locate(None, adapter_env.as_deref(), &support) {
        eprintln!("skipped: {name}: {error}");
        return None;
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    if tempest_process::find_executable_in(OsStr::new("node"), &path, &fixture.project).is_none() {
        eprintln!("skipped: {name}: node is unavailable on PATH");
        return None;
    }
    let row = DEBUGGEE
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
    let Some(fixture) = start_real(cx, "real_quitting_ends_a_live_debug_session") else {
        return;
    };
    let exit = fixture
        .view(cx)
        .read_with(cx, |view, _| view.debug_exit_for_test());
    cx.quit();
    assert!(exit.now_or_never().is_some(), "debug worker survived quit");
}

fn stopped(view: &mut Foundation, cx: &mut gpui::Context<Foundation>) {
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
                    server: tempest_lsp::lifecycle::ServerId(1),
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
            tempest_text::Buffer::new(&after),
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
    use tempest_dap::protocol::StackFrame;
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
fn the_console_tab_shows_session_output_and_takes_no_input(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    launch(&fixture, cx);
    let view = fixture.view(cx);
    view.update(cx, |view, cx| {
        view.debug_inject(
            SessionEvent::Output {
                session: SessionId::ROOT,
                category: tempest_dap::OutputCategory::Stdout,
                text: "Started server\n".into(),
                source: None,
                line: None,
            },
            cx,
        )
    });
    cx.run_until_parked();
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    click(&mut visual, "debug-tab-console");
    assert!(visual.debug_bounds("debug-console").is_some());
    assert!(visual.debug_bounds("debug-toolbar").is_none());
    visual.simulate_keystrokes("x enter");
    visual.run_until_parked();
    view.read_with(&visual, |view, _| {
        assert_eq!(
            view.debug.controller.console().next().unwrap().text,
            "Started server\n"
        );
        assert_eq!(view.debug_commands().len(), 1);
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
        ] {
            let fixture = node_fixture(cx, true);
            fs::write(fixture.project.join("server.js"), DEBUGGEE).unwrap();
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
        }
    }
}

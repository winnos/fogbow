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

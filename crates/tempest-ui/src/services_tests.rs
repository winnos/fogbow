use std::sync::Arc;

use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext};
use tempest_process::ExitStatus;

use crate::{
    actions,
    run_tests::{Fixture, IGNORE_TERM, JOB, text, wait},
    state::{
        dock::ToolWindowId,
        runs::{RunId, State},
        scenes::Step,
        theme::Appearance,
    },
    theme_adapter::ThemeAdapter,
};

fn arrange(f: &Fixture, step: Step, cx: &mut TestAppContext) {
    let view = f.view(cx);
    f.window
        .update(cx, |_, window, cx| {
            view.update(cx, |view, cx| {
                assert!(view.arrange_run_scene(step, window, cx))
            });
        })
        .unwrap();
}

fn click(f: &Fixture, selector: &'static str, cx: &mut TestAppContext) {
    let mut visual = VisualTestContext::from_window(f.window.into(), cx);
    let position = visual.debug_bounds(selector).expect(selector).center();
    visual.simulate_mouse_down(position, MouseButton::Left, Modifiers::default());
    visual.simulate_mouse_up(position, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
}

fn selected(f: &Fixture, cx: &mut TestAppContext) -> Option<RunId> {
    f.view(cx)
        .read_with(cx, |view, _| view.selected_service().map(|run| run.id))
}

#[gpui::test]
fn command_8_opens_services(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    cx.simulate_keystrokes(f.window.into(), "cmd-8");
    f.view(cx).read_with(cx, |view, _| {
        assert!(view.dock_focused());
        assert!(view.dock.showing(ToolWindowId::Services));
    });
    let mut visual = VisualTestContext::from_window(f.window.into(), cx);
    assert!(visual.debug_bounds("dock-tab-services").is_some());
    assert!(visual.debug_bounds("dock-empty").is_some());
}

#[gpui::test]
fn terminal_sessions_are_not_listed(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    arrange(&f, Step::DockTerminal, cx);
    f.view(cx).read_with(cx, |view, cx| {
        assert_eq!(view.terminal.as_ref().unwrap().read(cx).sessions.len(), 1);
    });
    cx.simulate_keystrokes(f.window.into(), "cmd-8");
    let mut visual = VisualTestContext::from_window(f.window.into(), cx);
    assert!(visual.debug_bounds("dock-empty").is_some());
    assert!(visual.debug_bounds("services-panel").is_none());
    let id = f.start("build", cx).unwrap();
    cx.simulate_keystrokes(f.window.into(), "cmd-8");
    let mut visual = VisualTestContext::from_window(f.window.into(), cx);
    assert_eq!(id, RunId(0));
    assert!(visual.debug_bounds("service-row-0").is_some());
    assert!(visual.debug_bounds("service-row-1").is_none());
    assert_eq!(selected(&f, cx), Some(id));
    assert!(f.leaders("build").is_empty());
}

#[gpui::test]
fn the_selected_run_console_matches_its_run_tab(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    arrange(&f, Step::Services, cx);
    let (dev, build) = f.view(cx).read_with(cx, |view, _| {
        let entries = view.runs.model.entries();
        (entries[0].id, entries[1].id)
    });
    let dev_grid = f.grid(dev, cx);
    let build_grid = f.grid(build, cx);
    let mut visual = VisualTestContext::from_window(f.window.into(), cx);
    assert_eq!((dev, build), (RunId(0), RunId(1)));
    assert!(visual.debug_bounds("services-console-0").is_some());
    assert!(dev_grid.has_layout());
    assert!(!build_grid.has_layout());
    assert!(text(&dev_grid).contains("VITE v7.2.2"));
    click(&f, "service-row-1", cx);
    let mut visual = VisualTestContext::from_window(f.window.into(), cx);
    assert!(visual.debug_bounds("services-console-1").is_some());
    assert!(build_grid.has_layout());
    assert!(text(&build_grid).contains("built in 1.2s"));
    cx.simulate_keystrokes(f.window.into(), "cmd-4");
    click(&f, "run-tab-1", cx);
    f.view(cx).read_with(cx, |view, _| {
        assert_eq!(view.runs.model.current().unwrap().id, build);
    });
    assert!(Arc::ptr_eq(&build_grid, &f.grid(build, cx)));
}

#[gpui::test]
fn stopping_from_services_kills_the_group(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.manager(IGNORE_TERM);
    let id = f.start("build", cx).unwrap();
    let job = f.wait_for_job("build", 0, cx);
    wait(cx, |cx| f.state(id, cx) == State::Running);
    cx.simulate_keystrokes(f.window.into(), "cmd-8");
    assert_eq!(id, RunId(0));
    click(&f, "service-stop-0", cx);
    assert_eq!(f.state(id, cx), State::Stopping);
    wait(cx, |cx| {
        f.state(id, cx) == State::Exited(ExitStatus::Signal(libc::SIGKILL))
    });
    job.assert_stopped();
    assert_eq!(selected(&f, cx), Some(id));
}

#[gpui::test]
fn rerun_from_services_reuses_the_run_and_leaves_no_old_child(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.manager(JOB);
    let id = f.start("build", cx).unwrap();
    let old = f.wait_for_job("build", 0, cx);
    let grid = f.grid(id, cx);
    cx.simulate_keystrokes(f.window.into(), "cmd-8");
    assert_eq!(id, RunId(0));
    click(&f, "service-rerun-0", cx);
    let new = f.wait_for_job("build", 1, cx);
    old.assert_stopped();
    assert_eq!(selected(&f, cx), Some(id));
    assert!(Arc::ptr_eq(&grid, &f.grid(id, cx)));
    f.view(cx).read_with(cx, |view, _| {
        assert_eq!(view.runs.model.entries().len(), 1);
        assert!(view.dock.showing(ToolWindowId::Services));
    });
    cx.quit();
    new.assert_stopped();
}

#[gpui::test]
fn the_url_button_is_shown_only_for_a_run_with_a_url(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    arrange(&f, Step::Services, cx);
    let enabled = |cx: &mut TestAppContext| {
        f.window
            .update(cx, |_, window, cx| {
                window.is_action_available(&actions::OpenInBrowser, cx)
            })
            .unwrap()
    };
    let mut visual = VisualTestContext::from_window(f.window.into(), cx);
    assert!(visual.debug_bounds("service-open-in-browser-0").is_some());
    assert!(visual.debug_bounds("service-open-in-browser-1").is_none());
    assert!(visual.debug_bounds("service-open-in-browser-2").is_none());
    assert!(enabled(cx));
    cx.simulate_keystrokes(f.window.into(), "down");
    assert_eq!(selected(&f, cx), Some(RunId(1)));
    assert!(!enabled(cx));
}

#[gpui::test]
fn the_services_row_offers_debug_in_browser_for_a_run_with_a_url(cx: &mut TestAppContext) {
    use crate::state::debug::{BrowserLaunchRequest, DebugCommand, LaunchKind};

    let f = Fixture::new(cx, true);
    arrange(&f, Step::Services, cx);
    let mut visual = VisualTestContext::from_window(f.window.into(), cx);
    assert!(visual.debug_bounds("service-debug-in-browser-0").is_some());
    assert!(visual.debug_bounds("service-debug-in-browser-1").is_none());
    assert!(visual.debug_bounds("service-debug-in-browser-2").is_none());
    let view = f.view(cx);
    view.update(cx, |view, cx| {
        view.runs.scene = None;
        view.debug.browser_paths = Some([Some("/bin/sleep".into()), None]);
        cx.notify();
    });
    cx.run_until_parked();
    click(&f, "service-debug-in-browser-0", cx);
    view.read_with(cx, |view, _| {
        let [DebugCommand::Launch(request)] = view.debug_commands() else {
            panic!("expected one browser launch");
        };
        let LaunchKind::Browser(browser) = &request.target else {
            panic!("expected a browser request");
        };
        assert_eq!(
            browser.request,
            BrowserLaunchRequest::Launch {
                url: Some("http://localhost:5173/".into())
            }
        );
    });
}

#[gpui::test]
fn stop_and_rerun_follow_the_services_selection(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.manager(JOB);
    let build_id = f.start("build", cx).unwrap();
    let build = f.wait_for_job("build", 0, cx);
    let test_id = f.start("test", cx).unwrap();
    let test = f.wait_for_job("test", 0, cx);
    cx.simulate_keystrokes(f.window.into(), "cmd-8 down");
    assert_eq!(selected(&f, cx), Some(test_id));
    cx.simulate_keystrokes(f.window.into(), "up");
    assert_eq!(selected(&f, cx), Some(build_id));
    f.view(cx).read_with(cx, |view, _| {
        assert_eq!(view.runs.model.current().unwrap().id, test_id);
    });
    cx.simulate_keystrokes(f.window.into(), "cmd-f2");
    wait(cx, |cx| matches!(f.state(build_id, cx), State::Exited(_)));
    build.assert_stopped();
    assert_eq!(f.state(test_id, cx), State::Running);
    assert!(!test.stopped());
    cx.simulate_keystrokes(f.window.into(), "cmd-r");
    let restarted = f.wait_for_job("build", 1, cx);
    assert_eq!(f.leaders("test").len(), 1);
    assert_eq!(selected(&f, cx), Some(build_id));
    cx.quit();
    restarted.assert_stopped();
    test.assert_stopped();
}

#[gpui::test]
fn the_services_scene_draws_once_in_both_themes(cx: &mut TestAppContext) {
    for appearance in [Appearance::Dark, Appearance::Light] {
        let f = Fixture::new(cx, true);
        cx.update(|app| app.set_global(ThemeAdapter::new(appearance)));
        arrange(&f, Step::Services, cx);
        let id = selected(&f, cx).unwrap();
        let first = f.grid(id, cx);
        arrange(&f, Step::Services, cx);
        assert_eq!(selected(&f, cx), Some(id));
        assert!(Arc::ptr_eq(&first, &f.grid(id, cx)));
        assert_eq!(text(&first).matches("VITE").count(), 1);
        let mut visual = VisualTestContext::from_window(f.window.into(), cx);
        for selector in [
            "services-panel",
            "service-row-0",
            "service-row-1",
            "service-row-2",
        ] {
            assert!(visual.debug_bounds(selector).is_some(), "{selector}");
        }
        for script in ["build", "dev", "test"] {
            assert!(f.leaders(script).is_empty());
        }
    }
}

#[gpui::test]
fn shared_run_actions_follow_focus_between_visible_run_and_services(cx: &mut TestAppContext) {
    use crate::state::dock::Side;

    let f = Fixture::new(cx, true);
    arrange(&f, Step::Services, cx);
    let view = f.view(cx);
    f.window
        .update(cx, |_, window, cx| {
            view.update(cx, |view, cx| {
                let entries = view.runs.model.entries();
                let (service, run) = (entries[0].id, entries[1].id);
                view.runs.model.activate(run);
                view.move_tool_window(ToolWindowId::Services, Side::Right, window, cx);
                view.show_tool_window(ToolWindowId::Run, window, cx);
                assert!(view.dock.showing(ToolWindowId::Services));
                assert_eq!(view.action_run().map(|entry| entry.id), Some(run));
                view.focus_editor(window, cx);
                assert_eq!(view.action_run().map(|entry| entry.id), Some(run));
                view.show_tool_window(ToolWindowId::Services, window, cx);
                assert_eq!(view.action_run().map(|entry| entry.id), Some(service));
                view.focus_editor(window, cx);
                assert_eq!(view.action_run().map(|entry| entry.id), Some(service));
            });
        })
        .unwrap();
}

#[gpui::test]
fn the_run_panel_stop_button_targets_its_own_run_with_services_visible(cx: &mut TestAppContext) {
    use crate::state::dock::Side;

    let f = Fixture::new(cx, true);
    f.manager(JOB);
    let service = f.start("build", cx).unwrap();
    let service_job = f.wait_for_job("build", 0, cx);
    let run = f.start("test", cx).unwrap();
    let run_job = f.wait_for_job("test", 0, cx);
    let view = f.view(cx);
    f.window
        .update(cx, |_, window, cx| {
            view.update(cx, |view, cx| {
                view.move_tool_window(ToolWindowId::Services, Side::Right, window, cx);
            });
        })
        .unwrap();
    assert_eq!(selected(&f, cx), Some(service));
    click(&f, "run-stop", cx);
    assert!(matches!(
        f.state(run, cx),
        State::Stopping | State::Exited(_)
    ));
    assert_eq!(f.state(service, cx), State::Running);
    wait(cx, |cx| matches!(f.state(run, cx), State::Exited(_)));
    run_job.assert_stopped();
    cx.quit();
    service_job.assert_stopped();
}

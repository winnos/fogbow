use std::{process::Command, time::Instant};

use gpui::{AnyWindowHandle, Context, TestAppContext};
use tempest_process::ExitStatus;
use tempest_run::Target;
use tempest_test::Scope;

use super::{Held, Holder, Mode, held};
use crate::{
    foundation::Foundation,
    refactor_test_support::Workbench,
    run::Console,
    run_tests,
    state::{
        runs::{Identity, RunId, State},
        terminal::Emulator,
        test_runs::LastRun,
        tooltip::Content,
    },
};

fn set_mode(view: &mut Foundation, mode: Mode, cx: &mut Context<Foundation>) {
    let mut settings = view.settings.clone();
    settings.keep_awake_mode = mode;
    view.apply_settings(Ok(settings), cx);
}

fn seed_run(view: &mut Foundation, console_only: bool) -> RunId {
    let id = view
        .runs
        .model
        .start(
            Identity::Saved("Run".into()),
            "Run",
            Target::Command {
                line: "true".into(),
                cwd: view.project_root.clone().unwrap(),
            },
            Instant::now(),
        )
        .unwrap();
    view.runs.model.get_mut(id).unwrap().console_only = console_only;
    view.runs
        .consoles
        .insert(id, Console::new(Emulator::new(24, 80, true)));
    id
}

#[gpui::test]
fn mode_changes_and_quit_release_the_assertion(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(dir.path(), cx);
    work.update(|view, _, cx| {
        set_mode(view, Mode::On, cx);
        assert_eq!(held(cx), Held::On);
        set_mode(view, Mode::Off, cx);
        assert_eq!(held(cx), Held::Off);
        assert!(cx.global::<Holder>().assertion.is_none());

        set_mode(view, Mode::On, cx);
    });
    cx.quit();
    cx.update(|cx| {
        assert_eq!(held(cx), Held::Off);
        assert!(cx.global::<Holder>().assertion.is_none());
    });
}

#[gpui::test]
fn a_finished_run_releases_the_assertion_before_any_draw(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(dir.path(), cx);
    work.update(|view, _, cx| {
        let run = seed_run(view, false);
        set_mode(view, Mode::WhileRunning, cx);
        assert_eq!(held(cx), Held::Active);

        view.inject_run_finished(run, State::Exited(ExitStatus::Code(0)), cx);
        assert_eq!(held(cx), Held::Idle);
        assert!(cx.global::<Holder>().assertion.is_none());
    });
}

#[gpui::test]
fn console_only_runs_leave_while_running_idle(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(dir.path(), cx);
    work.update(|view, _, cx| {
        seed_run(view, true);
        set_mode(view, Mode::WhileRunning, cx);
        assert_eq!(held(cx), Held::Idle);
    });
}

#[gpui::test]
fn the_holder_stays_active_until_both_workbenches_are_idle(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut first = Workbench::new(dir.path(), cx);
    let mut second = Workbench::new(dir.path(), cx);
    let run = first.update(|view, _, cx| {
        let run = seed_run(view, false);
        set_mode(view, Mode::WhileRunning, cx);
        run
    });
    let second_run = second.update(|view, _, cx| {
        let run = seed_run(view, false);
        view.sync_status_items(cx);
        assert_eq!(held(cx), Held::Active);
        run
    });
    first.update(|view, _, cx| {
        view.inject_run_finished(run, State::Exited(ExitStatus::Code(0)), cx);
        assert_eq!(held(cx), Held::Active);
    });
    second.update(|view, _, cx| {
        view.inject_run_finished(second_run, State::Exited(ExitStatus::Code(0)), cx);
        assert_eq!(held(cx), Held::Idle);
    });
}

#[test]
fn a_failed_assertion_stays_failed_until_it_is_no_longer_wanted() {
    let mut holder = Holder {
        mode: Mode::On,
        ..Default::default()
    };
    holder.reconcile("Invalid\0name");
    assert_eq!(holder.held(), Held::Failed);
    holder.reconcile("Tempest retry test");
    assert_eq!(holder.held(), Held::Failed);
    holder.mode = Mode::Off;
    holder.reconcile("Tempest retry test");
    assert_eq!(holder.held(), Held::Off);
    holder.mode = Mode::On;
    holder.reconcile("Tempest retry test");
    assert_eq!(holder.held(), Held::On);
}

#[test]
fn dropping_the_holder_releases_its_native_assertion() {
    let name = format!("Tempest holder drop test {}", std::process::id());
    let is_held = || {
        let output = Command::new("/usr/bin/pmset")
            .args(["-g", "assertions"])
            .output()
            .unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout)
            .unwrap()
            .contains(&format!("PreventUserIdleSystemSleep named: \"{name}\""))
    };
    let mut holder = Holder {
        mode: Mode::On,
        ..Default::default()
    };
    holder.reconcile(&name);
    assert!(is_held());
    drop(holder);
    assert!(!is_held());
}

#[gpui::test]
fn closing_the_only_active_window_releases_the_assertion(cx: &mut TestAppContext) {
    let fixture = run_tests::Fixture::new(cx, true);
    let view = fixture.view(cx);
    view.update(cx, |view, cx| {
        seed_run(view, false);
        set_mode(view, Mode::WhileRunning, cx);
    });
    cx.update(|cx| assert_eq!(held(cx), Held::Active));
    drop(view);

    AnyWindowHandle::from(fixture.window)
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        assert_eq!(held(cx), Held::Idle);
        assert!(cx.global::<Holder>().assertion.is_none());
    });
}

#[gpui::test]
fn a_test_run_that_ends_releases_the_assertion_before_any_draw(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(dir.path(), cx);
    let root = work.root.clone();
    work.update(|view, _, cx| {
        set_mode(view, Mode::WhileRunning, cx);
        assert_eq!(held(cx), Held::Idle);
        let epoch = view.tests.state.begin(LastRun {
            package_dir: root.clone(),
            scope: Scope::File(root.join("example.test.ts")),
            options: Default::default(),
            coverage: false,
        });
        view.sync_status_items(cx);
        assert_eq!(held(cx), Held::Active);

        view.update_test_run(epoch, Err("runner failed".into()), cx);
        assert!(!view.tests.state.running);
        assert_eq!(held(cx), Held::Idle);
        assert!(cx.global::<Holder>().assertion.is_none());
    });
}

#[gpui::test]
fn stopping_and_failed_runs_neither_count_nor_keep_the_mac_awake(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(dir.path(), cx);
    work.visual.simulate_resize(gpui::size(
        crate::theme_adapter::length(1440.),
        crate::theme_adapter::length(900.),
    ));
    let run = work.update(|view, _, cx| {
        let run = seed_run(view, false);
        set_mode(view, Mode::WhileRunning, cx);
        assert_eq!(held(cx), Held::Active);
        run
    });
    for state in [State::Stopping, State::Failed("spawn failed".into())] {
        work.update(|view, _, cx| {
            view.runs.model.set_state(run, state.clone());
            view.sync_status_items(cx);
            assert_eq!(held(cx), Held::Idle, "{state:?}");
            cx.notify();
        });
        work.settle();
        work.read(|view, _| {
            assert_eq!(
                view.tooltips.content_for("status-item-terminals"),
                Some(Content::Text("Terminal — 0 live · Run — 0 running".into())),
                "{state:?}"
            );
        });
        work.update(|view, _, cx| {
            view.runs.model.set_state(run, State::Running);
            view.sync_status_items(cx);
            assert_eq!(held(cx), Held::Active);
        });
    }
}

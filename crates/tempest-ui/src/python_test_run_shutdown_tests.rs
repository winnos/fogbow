use gpui::TestAppContext;
use std::fs;

use super::*;
use crate::{
    project_switch::OpenRecentProject,
    python_tests::tests::setup_worker,
    run_tests::{Fixture, Job, wait},
};

fn start(cx: &mut TestAppContext) -> (Fixture, Job) {
    let fixture = Fixture::new(cx, true);
    let (file, view) = setup_worker(&fixture, cx);
    fs::write(fixture.project.join("sleep-pytest"), "").unwrap();
    view.update(cx, |view, cx| {
        view.run_tests(Scope::File(file), cx).unwrap()
    });
    let job = fixture.wait_for_job("test", 0, cx);
    (fixture, job)
}

#[gpui::test]
fn quit_stops_the_pytest_run(cx: &mut TestAppContext) {
    let (_fixture, job) = start(cx);
    // The native signal handler also calls App::quit.
    cx.quit();
    job.assert_stopped();
}

#[gpui::test]
fn project_switch_stops_the_pytest_run(cx: &mut TestAppContext) {
    let (fixture, job) = start(cx);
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
    job.assert_stopped();
}

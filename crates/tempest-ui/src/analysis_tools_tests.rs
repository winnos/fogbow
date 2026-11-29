use std::time::Duration;

use gpui::{Modifiers, TestAppContext};

use crate::{
    eslint::ESLINT_SERVER,
    eslint_tests::{Workbench, wait as wait_eslint},
    input::tests::setup,
    json_tests::{open_json, settle},
    project_errors_tests::{Project, save, show_project_tab, wait as wait_project, workbench},
    state::{actions::ActionId, analysis::Level, json::JSON_SERVER, project_problems::Status},
};

fn set_level(work: &Workbench, level: Level, cx: &mut TestAppContext) {
    work.owner
        .update(cx, |view, cx| view.set_highlighting_level(level, cx));
    cx.run_until_parked();
}

fn save_eslint(work: &Workbench, cx: &mut TestAppContext) {
    let revision = work
        .owner
        .read_with(cx, |view, _| view.documents.successful_save_revision());
    work.owner.update(cx, |view, cx| {
        view.save_document(view.documents.active.unwrap(), cx);
    });
    wait_eslint(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            view.documents.successful_save_revision() != revision
        })
    });
}

#[gpui::test]
fn eslint_does_not_lint_a_syntax_only_file_on_type_or_after_save(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, true, false);
    work.ready(cx);
    set_level(&work, Level::Syntax, cx);
    work.type_text("// gated edit\n", cx);
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    save_eslint(&work, cx);
    work.owner.read_with(cx, |view, _| {
        assert!(
            !view.code_quality.eslint.scheduler_running(),
            "gated lint was scheduled"
        );
    });
    assert_eq!(work.requests("lint").len(), 1);
}

#[gpui::test]
fn eslint_rows_disappear_when_a_file_is_gated_and_come_back_after_one_new_lint(
    cx: &mut TestAppContext,
) {
    let work = Workbench::new(cx, true, true, false);
    work.ready(cx);
    work.mark("hold-lint");
    work.type_text("// late lint\n", cx);
    cx.executor().advance_clock(Duration::from_millis(400));
    wait_eslint(cx, |_| work.requests("lint").len() == 2);
    set_level(&work, Level::Syntax, cx);
    work.release("hold-lint");
    wait_eslint(cx, |cx| {
        work.owner
            .read_with(cx, |view, _| !view.code_quality.eslint.scheduler_running())
    });
    work.owner.read_with(cx, |view, _| {
        let doc = view.documents.active().unwrap();
        assert!(
            doc.diagnostics
                .entries
                .iter()
                .chain(doc.held.entries.iter())
                .all(|row| row.server != ESLINT_SERVER),
            "a stale ESLint result survived the transition"
        );
    });

    set_level(&work, Level::All, cx);
    work.ready(cx);
    assert_eq!(work.requests("lint").len(), 3);
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert_eq!(work.requests("lint").len(), 3);

    work.owner.update(cx, |view, cx| {
        view.set_highlighting_level(Level::Syntax, cx);
        view.set_highlighting_level(Level::All, cx);
    });
    work.ready(cx);
    assert_eq!(work.requests("lint").len(), 4);
}

#[gpui::test]
fn power_save_stops_eslint_on_type_but_fix_all_still_runs(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, true, false);
    work.ready(cx);
    work.owner
        .update(cx, |view, cx| view.set_power_save(true, cx));
    cx.run_until_parked();
    work.type_text("// Power Save edit\n", cx);
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    work.fix_all(cx);
    wait_eslint(cx, |cx| work.document(cx).contains("n === 2"));
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert_eq!(work.requests("fix").len(), 1);
    assert_eq!(work.requests("lint").len(), 1);

    work.owner.update(cx, |view, _| {
        view.settings.actions_on_save_eslint_fix = true
    });
    work.type_text("const save = n == 4;\n", cx);
    save_eslint(&work, cx);
    let saved = std::fs::read_to_string(work.root.join("a.ts")).unwrap();
    assert!(saved.contains("n === 4"));
    assert_eq!(work.requests("fix").len(), 2);
    assert_eq!(work.requests("lint").len(), 1);
}

#[gpui::test]
fn an_eslint_config_save_in_power_save_reloads_once_when_it_ends(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, true, false);
    work.ready(cx);
    work.owner.update(cx, |view, cx| {
        view.set_power_save(true, cx);
        view.open_document(work.root.join("eslint.config.mjs"), cx);
    });
    wait_eslint(cx, |cx| {
        work.owner.read_with(cx, |view, _| view.documents_ready())
    });
    for edit in ["// one config save\n", "// another config save\n"] {
        work.type_text(edit, cx);
        save_eslint(&work, cx);
    }
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert_eq!(
        work.requests("lint").len(),
        1,
        "lint restarted during Power Save"
    );

    work.owner
        .update(cx, |view, cx| view.set_power_save(false, cx));
    wait_eslint(cx, |cx| {
        work.requests("lint").len() >= 3
            && work
                .owner
                .read_with(cx, |view, _| !view.code_quality.eslint.scheduler_running())
    });
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    let requests = work.requests("lint");
    assert_eq!(requests.len(), 3, "one lint per eligible tab");
    assert_eq!(
        requests[1]["reset"], true,
        "first request after resume reloads"
    );
    assert_eq!(
        requests[2]["reset"], false,
        "next request reuses the loaded config"
    );
    assert_eq!(work.pids().len(), 1);
}

#[gpui::test]
fn a_gated_json_file_reports_parse_errors_only_and_fetches_no_schema(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, b"");
    open_json(
        &owner,
        &mut visual,
        temp.path(),
        "data.json",
        r#"{"$schema":"https://example.invalid/never-load.json","x":}"#,
    );
    settle(&mut visual);
    let check = |visual: &gpui::VisualTestContext, schema_expected| {
        owner.read_with(visual, |view, _| {
            let doc = view.documents.active().unwrap();
            assert!(view.json_validation_ready(doc.id));
            let rows: Vec<_> = doc
                .diagnostics
                .entries
                .iter()
                .filter(|row| row.server == JSON_SERVER)
                .collect();
            assert_eq!(rows.len(), if schema_expected { 2 } else { 1 }, "{rows:?}");
            assert!(rows.iter().any(|row| row.message.contains("value")));
            assert_eq!(
                matches!(
                    view.json_status_for(doc.id),
                    Some(crate::state::json::SchemaStatus::Offline { .. })
                ),
                schema_expected
            );
        });
    };
    check(&visual, true);
    owner.update(&mut visual, |view, cx| {
        view.set_highlighting_level(Level::Syntax, cx)
    });
    settle(&mut visual);
    check(&visual, false);
    owner.update(&mut visual, |view, cx| {
        view.set_highlighting_level(Level::All, cx)
    });
    settle(&mut visual);
    check(&visual, true);
}

#[gpui::test]
fn gating_json_clears_schema_diagnostics_and_preserves_the_explicit_snapshot(
    cx: &mut TestAppContext,
) {
    let (temp, owner, mut visual) = setup(cx, b"");
    open_json(
        &owner,
        &mut visual,
        temp.path(),
        "package.json",
        r#"{"private":3}"#,
    );
    settle(&mut visual);
    owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.diagnostics.entries.len(), 1);
        assert!(view.json_schema_for(doc.id).is_some());
    });
    owner.update(&mut visual, |view, cx| view.set_power_save(true, cx));
    settle(&mut visual);
    owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        assert!(view.json_validation_ready(doc.id));
        assert!(doc.diagnostics.entries.is_empty());
        assert!(view.json_schema_for(doc.id).is_some());
    });
}

const COMPILER: &str = r#"
printf '%s\n' "$$" >> launches
printf 'note.txt(1,1): error TS2322: Incompatible type\n'
exit 2
"#;

#[gpui::test]
fn project_errors_pause_in_power_save_and_keep_the_last_report(cx: &mut TestAppContext) {
    let project = Project::new(COMPILER, true);
    let (window, owner) = workbench(cx, &project, None);
    wait_project(cx, |cx| {
        owner.read_with(cx, |view, _| {
            view.code_quality.project.problems.status == Status::Done
        })
    });
    let rows = owner.read_with(cx, |view, _| {
        view.code_quality.project.problems.rows.clone()
    });
    assert_eq!(rows.len(), 1);

    owner.update(cx, |view, cx| view.set_power_save(true, cx));
    let mut visual = show_project_tab(&owner, window, cx);
    save(&owner, window, cx);
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    owner.read_with(cx, |view, _| {
        let problems = &view.code_quality.project.problems;
        assert_eq!(
            problems.status,
            Status::Done,
            "automatic check started under Power Save"
        );
        assert_eq!(problems.rows, rows);
    });
    assert_eq!(project.launches().len(), 1);
    assert!(visual.debug_bounds("problems-project-paused").is_some());
}

#[gpui::test]
fn leaving_power_save_reruns_project_errors_after_a_save(cx: &mut TestAppContext) {
    let project = Project::new(COMPILER, true);
    let (window, owner) = workbench(cx, &project, None);
    wait_project(cx, |cx| {
        owner.read_with(cx, |view, _| {
            view.code_quality.project.problems.rows.len() == 1
        })
    });
    owner.update(cx, |view, cx| view.set_power_save(true, cx));
    save(&owner, window, cx);
    save(&owner, window, cx);
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    owner.read_with(cx, |view, _| {
        assert_eq!(view.code_quality.project.problems.status, Status::Done);
    });
    assert_eq!(project.launches().len(), 1);
    owner.update(cx, |view, cx| view.set_power_save(false, cx));
    wait_project(cx, |cx| {
        project.launches().len() == 2
            && owner.read_with(cx, |view, _| {
                view.code_quality.project.problems.status == Status::Done
            })
    });
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    assert_eq!(project.launches().len(), 2);
}

#[gpui::test]
fn refresh_project_errors_runs_in_power_save(cx: &mut TestAppContext) {
    let project = Project::new(COMPILER, true);
    let (window, owner) = workbench(cx, &project, None);
    wait_project(cx, |cx| {
        owner.read_with(cx, |view, _| {
            view.code_quality.project.problems.rows.len() == 1
        })
    });
    owner.update(cx, |view, cx| view.set_power_save(true, cx));
    let mut visual = show_project_tab(&owner, window, cx);
    let id = ActionId::from_identifier("RefreshProjectErrors").expect("registered action");
    owner.read_with(&visual, |view, _| {
        assert!(id.spec().palette_listable && id.spec().enabled(&view.action_context(), true));
    });
    visual.simulate_keystrokes("cmd-shift-p");
    visual.simulate_input("Refresh Project Errors");
    visual.simulate_keystrokes("enter");
    visual.update(|window, app| window.simulate_next_frame(app));
    visual.run_until_parked();
    wait_project(cx, |cx| {
        project.launches().len() == 2
            && owner.read_with(cx, |view, _| {
                view.code_quality.project.problems.status == Status::Done
            })
    });

    let bounds = visual
        .debug_bounds("refresh-project-errors")
        .expect("refresh button");
    visual.simulate_click(bounds.center(), Modifiers::default());
    wait_project(cx, |cx| {
        project.launches().len() == 3
            && owner.read_with(cx, |view, _| {
                view.code_quality.project.problems.status == Status::Done
            })
    });
    assert!(owner.read_with(cx, |view, _| view.power_save()));
}

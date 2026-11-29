use std::{
    fs,
    path::Path,
    time::{Duration, SystemTime},
};

use gpui::{TestAppContext, Window};
use tempest_process::ExitStatus;
use tempest_project::{ChangeKind, ProjectChange, ProjectEvent, TrustStore};
use tempest_run::{
    Target, detect,
    install::{NoticeState, fingerprint},
};

use crate::{
    actions,
    foundation::Foundation,
    install_notice::Armed,
    run_tests::{Fixture, JOB, wait},
    state::{
        actions::ActionId, dialog::Choice, dock::ToolWindowId, install_notice::Shown, menu::Effect,
        runs::State,
    },
    tree::{ContextMenuRequest, PackageManifestChanged},
};

fn update<R>(
    f: &Fixture,
    cx: &mut TestAppContext,
    work: impl FnOnce(&mut Foundation, &mut Window, &mut gpui::Context<Foundation>) -> R,
) -> R {
    let view = f.view(cx);
    f.window
        .update(cx, |_, window, cx| {
            view.update(cx, |view, cx| work(view, window, cx))
        })
        .unwrap()
}

fn arm(f: &Fixture, cx: &mut TestAppContext) {
    cx.update(|app| app.set_global(Armed));
    update(f, cx, |view, _, cx| view.sync_project_errors(cx));
    cx.run_until_parked();
}

// The shared run fixture declares no dependencies, which needs no install.
const MANIFEST: &str = r#"{"name":"example","dependencies":{"left-pad":"1.3.0"},"scripts":{"build":"exit 0","test":"exit 0"}}"#;

fn project(cx: &mut TestAppContext, trusted: bool) -> Fixture {
    // Open unarmed, so the first evaluation reads the manifest written below.
    cx.update(|app| {
        if app.has_global::<Armed>() {
            app.remove_global::<Armed>();
        }
    });
    let f = Fixture::new(cx, trusted);
    fs::write(f.project.join("package.json"), MANIFEST).unwrap();
    f
}

fn fixture(cx: &mut TestAppContext) -> Fixture {
    let f = project(cx, true);
    arm(&f, cx);
    f
}

fn shown(f: &Fixture, cx: &mut TestAppContext) -> Shown {
    f.view(cx).read_with(cx, |view, _| view.install_notice())
}

fn offer(f: &Fixture, cx: &mut TestAppContext) -> &'static str {
    match shown(f, cx) {
        Shown::Card { line, .. } => line,
        Shown::Hidden => panic!("expected an install offer"),
    }
}

fn checks(f: &Fixture, cx: &mut TestAppContext) -> usize {
    f.view(cx)
        .read_with(cx, |view, _| view.runs.install.completed_checks)
}

fn change(f: &Fixture, path: &str, cx: &mut TestAppContext) {
    let tree = f
        .view(cx)
        .read_with(cx, |view, _| view.project.clone().unwrap());
    tree.update(cx, |tree, cx| {
        tree.handle_watch_event(
            Ok(ProjectEvent::Changes(vec![ProjectChange {
                path: path.into(),
                kind: ChangeKind::Changed,
            }])),
            cx,
        );
    });
    cx.run_until_parked();
}

fn state_on_disk(f: &Fixture) -> NoticeState {
    NoticeState::load(&f.project.with_file_name("support"), &f.project)
}

fn hash(root: &Path) -> String {
    fingerprint(root, detect(root, root)).unwrap()
}

fn modified(path: &Path, seconds: u64) {
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds))
        .unwrap();
}

fn mark_fresh(f: &Fixture) {
    fs::create_dir_all(f.project.join("node_modules")).unwrap();
    let marker = f.project.join("node_modules/.package-lock.json");
    fs::write(&marker, "{}").unwrap();
    modified(&f.project.join("package.json"), 10);
    modified(&marker, 20);
}

fn dispatch_install(f: &Fixture, cx: &mut TestAppContext) {
    update(f, cx, |_, window, cx| {
        window.dispatch_action(Box::new(actions::RunInstall), cx)
    });
}

fn dismiss(f: &Fixture, cx: &mut TestAppContext) {
    update(f, cx, |_, window, cx| {
        window.dispatch_action(Box::new(actions::DismissInstallNotice), cx)
    });
    cx.run_until_parked();
}

fn exited(f: &Fixture, code: i32, cx: &mut TestAppContext) {
    wait(cx, |cx| {
        f.view(cx).read_with(cx, |view, _| {
            view.runs
                .model
                .current()
                .is_some_and(|run| run.state == State::Exited(ExitStatus::Code(code)))
        })
    });
    cx.run_until_parked();
}

#[gpui::test]
fn install_card_fits_inside_the_right_stripe_and_above_the_status_bar(cx: &mut TestAppContext) {
    use crate::theme_adapter::{ThemeAdapter, length};
    use gpui::{VisualTestContext, size};

    let f = fixture(cx);
    let mut visual = VisualTestContext::from_window(f.window.into(), cx);
    let (metric, inset, margin, stripe, status) = cx.update(|app| {
        let s = &app.global::<ThemeAdapter>().scales;
        (
            s.metric.notice_card_width,
            s.space.step_2,
            s.space.step_3,
            s.metric.stripe_width,
            s.metric.statusbar_height,
        )
    });
    for width in [800., 360.] {
        visual.simulate_resize(size(length(width), length(600.)));
        visual.run_until_parked();
        let card = visual.debug_bounds("install-notice").unwrap();
        let bounds = visual.update(|window, _| window.viewport_size());
        assert_eq!(card.right(), bounds.width - length(stripe + inset));
        assert_eq!(card.bottom(), bounds.height - length(status + inset));
        assert_eq!(
            card.size.width,
            length(metric.min(width - stripe - 2. * margin))
        );
        assert!(card.left() >= length(margin));
        for selector in [
            "install-notice-run",
            "install-notice-dismiss",
            "install-notice-close",
        ] {
            let control = visual.debug_bounds(selector).unwrap();
            assert!(control.left() >= card.left() && control.right() <= card.right());
            assert!(control.top() >= card.top() && control.bottom() <= card.bottom());
        }
    }
}

#[gpui::test]
fn install_card_waits_behind_dialogs_popups_and_menus(cx: &mut TestAppContext) {
    use crate::state::{dialog::Dialog, menu::Row, refactor_scenes::RefactorScene, tooltip::Rect};
    use gpui::VisualTestContext;

    let f = fixture(cx);
    let mut visual = VisualTestContext::from_window(f.window.into(), cx);
    let source = f.project.join("src/refactor/consumer.ts");
    fs::create_dir_all(source.parent().unwrap()).unwrap();
    fs::write(
        &source,
        "const namedExample = 1;\nconsole.log(namedExample);\n",
    )
    .unwrap();
    update(&f, cx, |view, _, cx| view.open_document(source.clone(), cx));
    cx.run_until_parked();

    for (surface, open) in [
        ("dialog", 0),
        ("run dialog", 1),
        ("rename dialog", 2),
        ("move dialog", 3),
        ("clone dialog", 4),
        ("popup", 5),
        ("menu", 6),
    ] {
        assert!(visual.debug_bounds("install-notice").is_some(), "{surface}");
        update(&f, cx, |view, window, cx| {
            match open {
                0 => view.dialog = Some(Dialog::trust(f.project.display().to_string())),
                1 => view.open_run_dialog(window, cx),
                2 => view.arrange_symbol_rename_scene(RefactorScene::RenameDialog, window, cx),
                3 => view.open_move_dialog(source.clone(), window, cx),
                4 => view.show_clone_dialog(f.project.clone(), window, cx),
                5 => view.open_palette(window, cx),
                6 => view.open_choice_menu(
                    vec![Row::choice("Run Install".into(), 0)],
                    Rect {
                        x: 0.,
                        y: 0.,
                        width: 0.,
                        height: 0.,
                    },
                    cx,
                ),
                _ => unreachable!(),
            }
            cx.notify();
        });
        cx.run_until_parked();
        f.view(cx).read_with(cx, |view, _| {
            assert!(
                match open {
                    0 => view.dialog.is_some(),
                    1 => view.run_dialog.is_some(),
                    2 => view.rename.dialog_open(),
                    3 => view.move_dialog.is_some(),
                    4 => view.clone_dialog.is_some(),
                    5 => view.popup.is_some(),
                    6 => view.menu.is_some(),
                    _ => unreachable!(),
                },
                "{surface} did not open"
            );
        });
        assert!(visual.debug_bounds("install-notice").is_none(), "{surface}");
        assert_eq!(offer(&f, cx), "npm install");
        update(&f, cx, |view, window, cx| {
            match open {
                0 => view.dialog = None,
                1 => view.run_dialog = None,
                2 => view.cancel_symbol_rename(cx),
                3 => view.move_dialog = None,
                4 => view.clone_dialog = None,
                5 => view.close_popup(window, cx),
                6 => view.clear_menu(cx),
                _ => unreachable!(),
            }
            view.focus_editor(window, cx);
        });
        cx.run_until_parked();
    }
    assert!(visual.debug_bounds("install-notice").is_some());
}

#[gpui::test]
fn history_filter_hides_the_install_card_and_closing_it_restores_the_card(cx: &mut TestAppContext) {
    use crate::state::local_history::Scope;
    use gpui::VisualTestContext;

    let f = fixture(cx);
    let mut visual = VisualTestContext::from_window(f.window.into(), cx);
    fs::write(f.project.join("note.txt"), "current\n").unwrap();
    let id = update(&f, cx, |view, _, cx| {
        view.open_local_history_tab(Scope::File("note.txt".into()), None, cx)
            .unwrap()
    });
    cx.run_until_parked();
    assert!(visual.debug_bounds("install-notice").is_some());
    update(&f, cx, |view, window, cx| {
        view.open_history_filter(id, window, cx)
    });
    cx.run_until_parked();
    assert!(visual.debug_bounds("install-notice").is_none());
    visual.simulate_keystrokes("escape");
    assert!(visual.debug_bounds("install-notice").is_some());
}

#[gpui::test]
fn the_install_card_occludes_the_editor_and_its_close_dismisses_without_taking_focus(
    cx: &mut TestAppContext,
) {
    use crate::{git_gutter_tests::click, state::focus::FocusRegion};
    use gpui::VisualTestContext;

    let f = fixture(cx);
    let mut visual = VisualTestContext::from_window(f.window.into(), cx);
    let path = f.project.join("notes.txt");
    fs::write(&path, "sample text\n".repeat(100)).unwrap();
    update(&f, cx, |view, window, cx| {
        view.open_document(path, cx);
        view.focus_editor(window, cx);
    });
    cx.run_until_parked();
    let caret = |cx: &mut TestAppContext| {
        f.view(cx).read_with(cx, |view, _| {
            assert_eq!(view.focus.owner(), FocusRegion::Editor);
            view.caret_position().unwrap()
        })
    };
    let original = caret(cx);
    let focus = visual.update(|window, cx| window.focused(cx));
    assert!(focus.is_some());
    let card = visual.debug_bounds("install-notice").unwrap();
    let covered = card.center();
    click(&mut visual, covered);
    assert_eq!(caret(cx), original);
    assert_eq!(visual.update(|window, cx| window.focused(cx)), focus);
    let close = visual
        .debug_bounds("install-notice-close")
        .unwrap()
        .center();
    click(&mut visual, close);
    cx.run_until_parked();
    assert!(visual.debug_bounds("install-notice").is_none());
    assert_eq!(caret(cx), original);
    assert_eq!(visual.update(|window, cx| window.focused(cx)), focus);
    assert_eq!(state_on_disk(&f).dismissed, Some(hash(&f.project)));
    click(&mut visual, covered);
    assert_ne!(caret(cx), original);
}

#[gpui::test]
fn install_card_buttons_dismiss_or_hide_immediately_on_run(cx: &mut TestAppContext) {
    use crate::git_gutter_tests::click;
    use gpui::VisualTestContext;

    let dismissed = fixture(cx);
    let mut visual = VisualTestContext::from_window(dismissed.window.into(), cx);
    let button = visual
        .debug_bounds("install-notice-dismiss")
        .unwrap()
        .center();
    click(&mut visual, button);
    cx.run_until_parked();
    assert!(visual.debug_bounds("install-notice").is_none());
    assert_eq!(
        state_on_disk(&dismissed).dismissed,
        Some(hash(&dismissed.project))
    );

    let f = fixture(cx);
    f.manager(JOB);
    let mut visual = VisualTestContext::from_window(f.window.into(), cx);
    let button = visual.debug_bounds("install-notice-run").unwrap().center();
    click(&mut visual, button);
    assert!(visual.debug_bounds("install-notice").is_none());
    wait(cx, |cx| {
        f.view(cx)
            .read_with(cx, |view, _| view.dock.showing(ToolWindowId::Run))
    });
    assert!(visual.debug_bounds("install-notice").is_none());
    update(&f, cx, |view, _, cx| view.request_quit(cx));
}

#[gpui::test]
fn install_card_stays_out_of_welcome_and_the_projectless_workbench(cx: &mut TestAppContext) {
    use gpui::VisualTestContext;

    let f = fixture(cx);
    let mut visual = VisualTestContext::from_window(f.window.into(), cx);
    assert!(visual.debug_bounds("install-notice").is_some());
    update(&f, cx, |view, _, cx| {
        view.welcome = Some(crate::welcome::Welcome::new());
        view.project_root = None;
        view.project = None;
        assert!(view.welcome_visible());
        assert!(!view.install_card_can_render());
        cx.notify();
    });
    assert!(visual.debug_bounds("install-notice").is_none());
    let note = f.project.join("note.txt");
    fs::write(&note, "standalone\n").unwrap();
    update(&f, cx, |view, _, cx| view.open_document(note, cx));
    cx.run_until_parked();
    f.view(cx).read_with(cx, |view, _| {
        assert!(view.is_projectless_workbench());
        assert!(!view.welcome_visible());
    });
    assert!(visual.debug_bounds("install-notice").is_none());
}

#[gpui::test]
fn unarmed_does_not_evaluate_a_trusted_project(cx: &mut TestAppContext) {
    let f = project(cx, true);
    update(&f, cx, |view, _, cx| view.sync_project_errors(cx));
    change(&f, "package.json", cx);
    assert_eq!(shown(&f, cx), Shown::Hidden);
    assert_eq!(checks(&f, cx), 0);
    let mut visual = gpui::VisualTestContext::from_window(f.window.into(), cx);
    assert!(visual.debug_bounds("install-notice").is_none());
}

#[gpui::test]
fn opening_a_trusted_project_offers_npm_install(cx: &mut TestAppContext) {
    let f = fixture(cx);
    assert_eq!(offer(&f, cx), "npm install");
    assert_eq!(checks(&f, cx), 1);
}

#[gpui::test]
fn waiting_for_trust_and_declining_trust_both_block_evaluation(cx: &mut TestAppContext) {
    let f = project(cx, false);
    arm(&f, cx);
    assert_eq!(shown(&f, cx), Shown::Hidden);
    update(&f, cx, |view, _, cx| {
        view.respond_dialog(Choice::DontTrust, cx)
    });
    change(&f, "package.json", cx);
    assert_eq!(shown(&f, cx), Shown::Hidden);
    assert_eq!(checks(&f, cx), 0);
    update(&f, cx, |view, _, _| {
        assert!(!view.action_context().install_available)
    });
}

#[gpui::test]
fn opening_a_pnpm_project_offers_pnpm_install(cx: &mut TestAppContext) {
    let f = project(cx, true);
    fs::write(f.project.join("pnpm-lock.yaml"), "lockfileVersion: '9.0'").unwrap();
    arm(&f, cx);
    assert_eq!(offer(&f, cx), "pnpm install");
}

#[gpui::test]
fn evaluation_completes_after_the_ui_update(cx: &mut TestAppContext) {
    let f = project(cx, true);
    cx.update(|app| app.set_global(Armed));
    update(&f, cx, |view, _, cx| {
        view.sync_project_errors(cx);
        assert_eq!(view.runs.install.completed_checks, 0);
        assert_eq!(view.install_notice(), Shown::Hidden);
    });
    cx.run_until_parked();
    assert_eq!(offer(&f, cx), "npm install");
}

#[gpui::test]
fn a_result_for_the_previous_project_is_ignored(cx: &mut TestAppContext) {
    let f = project(cx, true);
    let support = f.project.with_file_name("support");
    TrustStore::load(&support).trust(&f.next).unwrap();
    fs::write(
        f.next.join("package.json"),
        r#"{"packageManager":"pnpm@9","dependencies":{"left-pad":"1.3.0"}}"#,
    )
    .unwrap();
    cx.update(|app| app.set_global(Armed));
    update(&f, cx, |view, _, cx| {
        view.sync_project_errors(cx);
        view.open_project(f.next.clone(), cx);
        view.begin_folder_trust(support, cx);
    });
    cx.run_until_parked();
    assert_eq!(offer(&f, cx), "pnpm install");
    assert_eq!(checks(&f, cx), 1);
}

#[gpui::test]
fn a_package_manifest_change_from_the_tree_rechecks(cx: &mut TestAppContext) {
    let f = fixture(cx);
    fs::write(
        f.project.join("package.json"),
        r#"{"packageManager":"yarn@1","dependencies":{"left-pad":"1.3.0"}}"#,
    )
    .unwrap();
    change(&f, "package.json", cx);
    assert_eq!(offer(&f, cx), "yarn install");
    assert_eq!(checks(&f, cx), 2);
}

#[gpui::test]
fn the_package_manifest_event_rechecks_on_its_own(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let tree = f
        .view(cx)
        .read_with(cx, |view, _| view.project.clone().unwrap());
    tree.update(cx, |_, cx| cx.emit(PackageManifestChanged));
    cx.run_until_parked();
    assert_eq!(checks(&f, cx), 2);
}

#[gpui::test]
fn a_lockfile_change_rechecks_and_rearms_a_dismissal(cx: &mut TestAppContext) {
    let f = fixture(cx);
    dismiss(&f, cx);
    fs::write(f.project.join("package-lock.json"), "{}").unwrap();
    change(&f, "package-lock.json", cx);
    assert_eq!(offer(&f, cx), "npm install");
    assert_eq!(checks(&f, cx), 2);
}

#[gpui::test]
fn unrelated_source_changes_do_not_recheck(cx: &mut TestAppContext) {
    let f = fixture(cx);
    change(&f, "src/a.ts", cx);
    assert_eq!(checks(&f, cx), 1);
}

#[gpui::test]
fn project_error_sync_is_inert_during_shutdown(cx: &mut TestAppContext) {
    let f = project(cx, true);
    update(&f, cx, |view, _, _| drop(view.code_quality.shutdown()));
    arm(&f, cx);
    change(&f, "package.json", cx);
    assert_eq!(checks(&f, cx), 0);
    assert_eq!(shown(&f, cx), Shown::Hidden);
}

#[gpui::test]
fn run_install_opens_one_command_run_at_the_root_and_hides_the_offer(cx: &mut TestAppContext) {
    let f = fixture(cx);
    f.manager(
        r#"printf '%s\n' "$PWD" "$@" > invoked
/bin/mkdir node_modules
"#,
    );
    dispatch_install(&f, cx);
    exited(&f, 0, cx);
    update(&f, cx, |view, _, _| {
        assert!(view.dock.showing(ToolWindowId::Run));
        assert_eq!(view.install_notice(), Shown::Hidden);
        assert_eq!(view.runs.model.entries().len(), 1);
        assert_eq!(
            view.runs.model.current().unwrap().target,
            Target::Command {
                line: "npm install".into(),
                cwd: f.project.clone(),
            }
        );
    });
    assert_eq!(
        fs::read_to_string(f.project.join("invoked")).unwrap(),
        format!("{}\ninstall\n", f.project.display())
    );
}

#[gpui::test]
fn a_running_install_hides_the_offer_and_quit_reaps_it(cx: &mut TestAppContext) {
    let f = fixture(cx);
    f.manager(JOB);
    dispatch_install(&f, cx);
    let job = f.wait_for_job("", 0, cx);
    assert_eq!(shown(&f, cx), Shown::Hidden);
    change(&f, "package-lock.json", cx);
    assert_eq!(shown(&f, cx), Shown::Hidden);
    update(&f, cx, |view, _, _| {
        assert!(!view.action_context().install_available)
    });
    cx.quit();
    job.assert_stopped();
}

#[gpui::test]
fn successful_install_records_the_post_install_fingerprint(cx: &mut TestAppContext) {
    let f = fixture(cx);
    f.manager("/bin/mkdir node_modules && printf '{}' > package-lock.json");
    let before = hash(&f.project);
    dispatch_install(&f, cx);
    exited(&f, 0, cx);
    let after = hash(&f.project);
    assert_ne!(before, after);
    assert_eq!(state_on_disk(&f).installed.as_deref(), Some(after.as_str()));
    assert_eq!(checks(&f, cx), 3); // Open, click recheck, exit.
    change(&f, "package-lock.json", cx);
    assert_eq!(shown(&f, cx), Shown::Hidden);
}

#[gpui::test]
fn failed_install_records_nothing_and_stays_hidden_until_a_trigger(cx: &mut TestAppContext) {
    let f = fixture(cx);
    f.manager("exit 7");
    dispatch_install(&f, cx);
    exited(&f, 7, cx);
    update(&f, cx, |view, _, cx| view.sync_project_errors(cx));
    cx.run_until_parked();
    assert_eq!(checks(&f, cx), 3);
    assert_eq!(state_on_disk(&f), NoticeState::default());
    assert_eq!(shown(&f, cx), Shown::Hidden);
    update(&f, cx, |view, _, cx| {
        view.refresh_install_notice(cx);
        assert_eq!(view.install_notice(), Shown::Hidden);
    });
    cx.run_until_parked();
    assert_eq!(offer(&f, cx), "npm install");
}

#[gpui::test]
fn run_rechecks_and_clears_an_install_completed_in_the_terminal(cx: &mut TestAppContext) {
    let f = fixture(cx);
    f.manager("exit 7");
    mark_fresh(&f);
    assert_eq!(offer(&f, cx), "npm install");
    dispatch_install(&f, cx);
    cx.run_until_parked();
    assert_eq!(shown(&f, cx), Shown::Hidden);
    update(&f, cx, |view, _, _| {
        assert!(view.runs.model.entries().is_empty())
    });
    assert_eq!(state_on_disk(&f).installed, Some(hash(&f.project)));
}

#[gpui::test]
fn dismissal_persists_across_reopen_and_dependency_edits_rearm(cx: &mut TestAppContext) {
    let f = fixture(cx);
    dismiss(&f, cx);
    assert_eq!(state_on_disk(&f).dismissed, Some(hash(&f.project)));
    let support = f.project.with_file_name("support");
    update(&f, cx, |view, _, cx| {
        view.open_project(f.project.clone(), cx);
        view.begin_folder_trust(support, cx);
    });
    cx.run_until_parked();
    assert_eq!(shown(&f, cx), Shown::Hidden);
    fs::write(
        f.project.join("package.json"),
        r#"{"dependencies":{"tempest-example":"1"}}"#,
    )
    .unwrap();
    change(&f, "package.json", cx);
    assert_eq!(offer(&f, cx), "npm install");
}

#[gpui::test]
fn touching_and_editing_scripts_do_not_rearm_a_dismissal(cx: &mut TestAppContext) {
    let f = fixture(cx);
    dismiss(&f, cx);
    let manifest = f.project.join("package.json");
    modified(&manifest, 30);
    change(&f, "package.json", cx);
    assert_eq!(shown(&f, cx), Shown::Hidden);
    fs::write(
        manifest,
        r#"{"dependencies":{"left-pad":"1.3.0"},"scripts":{"build":"another command"}}"#,
    )
    .unwrap();
    change(&f, "package.json", cx);
    assert_eq!(shown(&f, cx), Shown::Hidden);
}

#[gpui::test]
fn a_fresh_baseline_suppresses_touches_and_scripts_edits_but_not_dependency_edits(
    cx: &mut TestAppContext,
) {
    let f = project(cx, true);
    mark_fresh(&f);
    arm(&f, cx);
    let manifest = f.project.join("package.json");
    assert_eq!(state_on_disk(&f).installed, Some(hash(&f.project)));
    modified(&manifest, 30);
    change(&f, "package.json", cx);
    assert_eq!(shown(&f, cx), Shown::Hidden);
    fs::write(
        &manifest,
        r#"{"dependencies":{"left-pad":"1.3.0"},"scripts":{"build":"another command"}}"#,
    )
    .unwrap();
    change(&f, "package.json", cx);
    assert_eq!(shown(&f, cx), Shown::Hidden);
    fs::write(manifest, r#"{"devDependencies":{"tempest-example":"1"}}"#).unwrap();
    change(&f, "package.json", cx);
    assert_eq!(offer(&f, cx), "npm install");
}

#[gpui::test]
fn dismiss_action_follows_the_offer_and_run_stays_available_after_dismissal(
    cx: &mut TestAppContext,
) {
    let f = fixture(cx);
    update(&f, cx, |view, _, _| {
        assert!(view.action_context().install_notice)
    });
    dismiss(&f, cx);
    update(&f, cx, |view, _, _| {
        assert!(!view.action_context().install_notice);
        assert!(view.action_context().install_available);
    });
    f.manager("exit 0");
    dispatch_install(&f, cx);
    exited(&f, 0, cx);
}

#[gpui::test]
fn the_tree_menu_offers_install_only_on_the_root_package_json(cx: &mut TestAppContext) {
    let f = fixture(cx);
    dismiss(&f, cx);
    f.manager("exit 0");
    for path in ["nested/package.json", "package.json"] {
        update(&f, cx, |view, _, cx| {
            view.open_tree_menu(
                ContextMenuRequest {
                    key: crate::state::tree::NodeKey::new(),
                    path: f.project.join(path),
                    folder: false,
                    expanded: false,
                    pointer: Default::default(),
                    label: Default::default(),
                },
                cx,
            );
            let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
            assert_eq!(
                rows.last()
                    .filter(|row| row.enabled)
                    .and_then(|row| row.action)
                    == Some(ActionId::RunInstall),
                path == "package.json"
            );
            if path != "package.json" {
                assert!(
                    rows.iter()
                        .all(|row| row.action != Some(ActionId::RunInstall))
                );
            }
        });
    }
    cx.run_until_parked();
    update(&f, cx, |view, window, cx| {
        view.menu_effect(Effect::Run(ActionId::RunInstall), window, cx)
    });
    exited(&f, 0, cx);
}

#[gpui::test]
fn switching_projects_reaps_a_running_install(cx: &mut TestAppContext) {
    let f = fixture(cx);
    f.manager(JOB);
    dispatch_install(&f, cx);
    let job = f.wait_for_job("", 0, cx);
    cx.update(|app| {
        app.dispatch_action(&crate::project_switch::OpenRecentProject {
            path: f.next.clone(),
        })
    });
    wait(cx, |cx| {
        f.view(cx)
            .read_with(cx, |view, _| view.project_root.as_ref() == Some(&f.next))
    });
    job.assert_stopped();
}

#[gpui::test]
fn missing_modules_at_the_installed_fingerprint_offer_one_install_after_reopen(
    cx: &mut TestAppContext,
) {
    let f = project(cx, true);
    mark_fresh(&f);
    arm(&f, cx);
    assert_eq!(state_on_disk(&f).installed, Some(hash(&f.project)));
    fs::remove_dir_all(f.project.join("node_modules")).unwrap();
    let support = f.project.with_file_name("support");
    update(&f, cx, |view, _, cx| {
        view.open_project(f.project.clone(), cx);
        view.begin_folder_trust(support, cx);
    });
    cx.run_until_parked();
    update(&f, cx, |view, _, _| {
        assert!(
            ActionId::RunInstall
                .spec()
                .enabled(&view.action_context(), true)
        );
    });
    assert_eq!(offer(&f, cx), "npm install");
}

#[gpui::test]
fn a_project_with_nothing_to_install_shows_no_card_after_open_or_after_install(
    cx: &mut TestAppContext,
) {
    let f = Fixture::new(cx, true);
    let manifest = fs::read_to_string(f.project.join("package.json")).unwrap();
    assert!(!manifest.contains("ependencies") && !manifest.contains("workspaces"));
    arm(&f, cx);
    assert_eq!(shown(&f, cx), Shown::Hidden);
    update(&f, cx, |view, _, _| {
        assert!(!view.action_context().install_available)
    });

    // An install with nothing to install writes a lockfile and no node_modules.
    fs::write(f.project.join("package-lock.json"), "{}").unwrap();
    change(&f, "package-lock.json", cx);
    assert_eq!(checks(&f, cx), 2);
    assert_eq!(shown(&f, cx), Shown::Hidden);
    assert!(!f.project.join("node_modules").exists());

    let support = f.project.with_file_name("support");
    update(&f, cx, |view, _, cx| {
        view.open_project(f.project.clone(), cx);
        view.begin_folder_trust(support, cx);
    });
    cx.run_until_parked();
    assert_eq!(shown(&f, cx), Shown::Hidden);
    let mut visual = gpui::VisualTestContext::from_window(f.window.into(), cx);
    assert!(visual.debug_bounds("install-notice").is_none());
}

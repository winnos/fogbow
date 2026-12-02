use gpui::{Entity, EntityInputHandler, TestAppContext, VisualTestContext, Window};

use crate::{
    foundation::Foundation,
    git_test_support::Fixture,
    git_tests::mount,
    owned_popup::Owned,
    state::{
        actions::ActionId, dock::ToolWindowId, focus::FocusRegion, git_history::Scope,
        scenes::GitScene, theme::Appearance, vcs::SyncOperation,
    },
    theme_adapter::ThemeAdapter,
};

struct Workbench {
    owner: Entity<Foundation>,
    visual: VisualTestContext,
}

impl Workbench {
    fn new(fixture: &Fixture, cx: &mut TestAppContext) -> Self {
        let owner = mount(fixture, cx);
        let window = cx.update(|app| app.windows()[0]);
        Self {
            owner,
            visual: VisualTestContext::from_window(window, cx),
        }
    }

    fn read<T>(&self, f: impl FnOnce(&Foundation) -> T) -> T {
        self.owner.read_with(&self.visual, |view, _| f(view))
    }

    fn update<T>(
        &mut self,
        f: impl FnOnce(&mut Foundation, &mut Window, &mut gpui::Context<Foundation>) -> T,
    ) -> T {
        self.visual
            .update(|window, cx| self.owner.update(cx, |view, cx| f(view, window, cx)))
    }

    fn draw(&mut self) {
        self.visual.run_until_parked();
        self.visual.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
            window.simulate_next_frame(cx);
        });
    }

    fn drain_git(&mut self) {
        self.visual.run_until_parked();
        self.read(|view| view.git.session.as_ref().unwrap().drain());
        self.draw();
    }

    fn open_popup(&mut self) {
        self.draw();
        self.visual.simulate_keystrokes("ctrl-v");
        self.draw();
        assert!(self.visual.debug_bounds("vcs-operations").is_some());
    }

    fn press(&mut self, key: &str) {
        self.visual.simulate_keystrokes(key);
        self.draw();
    }

    fn query(&mut self, text: &str) {
        self.visual.simulate_input(text);
        self.draw();
    }

    fn visible_actions(&self) -> Vec<ActionId> {
        self.read(|view| {
            let Some(Owned::VcsOperations { items, .. }) = view.owned_popup() else {
                panic!("VCS Operations is closed");
            };
            view.popup
                .as_ref()
                .unwrap()
                .state
                .filtered
                .iter()
                .map(|row| items[row.index].action)
                .collect()
        })
    }
}

#[gpui::test]
fn enter_runs_the_selected_row_after_closing_the_popup(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let mut work = Workbench::new(&fixture, cx);
    work.open_popup();
    work.query("sta");
    work.visual.update(|window, cx| {
        assert!(window.dispatch_keystroke(gpui::Keystroke::parse("enter").unwrap(), cx));
        let view = work.owner.read(cx);
        assert!(view.popup.is_none());
        assert!(view.git.stash.form.is_none());
        assert_eq!(view.popup_action, Some(ActionId::StashChanges));
    });
    work.draw();
    work.draw();
    assert!(work.read(|view| view.git.stash.form.is_some()));
}

#[gpui::test]
fn a_disabled_row_is_not_run(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let mut work = Workbench::new(&fixture, cx);
    work.open_popup();
    work.press("9");
    work.query("rollback");
    assert_eq!(work.visible_actions(), [ActionId::RollbackHunk]);
    work.press("enter");
    work.read(|view| {
        assert!(view.popup.is_some());
        assert!(view.popup_action.is_none());
        assert!(view.hunk_popup.is_none());
    });
}

#[gpui::test]
fn typing_filters_the_rows(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let mut work = Workbench::new(&fixture, cx);
    work.open_popup();
    assert_eq!(work.visible_actions().len(), 9);
    work.query("sta");
    assert_eq!(work.visible_actions(), [ActionId::StashChanges]);
    assert!(work.visual.debug_bounds("vcs-operation-6").is_some());
    assert!(work.visual.debug_bounds("vcs-operation-1").is_none());
    work.press("3");
    assert!(work.visible_actions().is_empty());
    assert_eq!(
        work.read(|view| view.line_input.as_ref().unwrap().text()),
        "sta3"
    );
}

#[gpui::test]
fn a_digit_opens_commit_from_the_unfiltered_popup(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let mut work = Workbench::new(&fixture, cx);
    work.open_popup();
    work.press("1");
    work.draw();
    assert!(work.read(|view| view.popup.is_none() && view.dock.showing(ToolWindowId::Commit)));
}

#[gpui::test]
fn telex_enter_commits_marked_text_instead_of_running_a_row(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let mut work = Workbench::new(&fixture, cx);
    work.open_popup();
    work.update(|view, window, cx| {
        view.replace_and_mark_text_in_range(None, "tiếng", None, window, cx)
    });
    work.press("tab");
    assert_eq!(
        work.read(|view| view.input_composition().unwrap().text.clone()),
        "tiếng"
    );
    work.press("escape");
    assert_eq!(work.visible_actions().len(), 9);
    work.update(|view, window, cx| {
        view.replace_and_mark_text_in_range(None, "sta", None, window, cx)
    });
    work.draw();
    assert_eq!(work.visible_actions(), [ActionId::StashChanges]);
    work.press("enter");
    work.read(|view| {
        assert!(view.input_composition().is_none());
        assert_eq!(view.popup.as_ref().unwrap().state.query(), "sta");
        assert!(view.git.stash.form.is_none());
    });
    work.press("enter");
    work.draw();
    assert!(work.read(|view| view.git.stash.form.is_some()));
}

#[gpui::test]
fn pull_integrates_the_upstream_through_the_sync_path(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.commit_file("README.md", "base\n");
    fixture.bare_remote();
    fixture.git(&["push", "-u", "origin", "main"]);
    fixture.git(&["switch", "-c", "advance"]);
    let upstream = fixture.commit_file("README.md", "upstream\n");
    fixture.git(&["push", "origin", "HEAD:main"]);
    fixture.git(&["switch", "main"]);
    let local = fixture.commit_file("local.txt", "local\n");
    fixture.git(&["config", "pull.rebase", "true"]);
    // Update Project would also fetch this missing, non-upstream remote.
    let missing = format!(
        "file://{}",
        fixture.root.with_file_name("missing.git").display()
    );
    fixture.git(&["remote", "add", "other", &missing]);
    let hook = fixture.sleeping_hook("post-merge");
    let mut work = Workbench::new(&fixture, cx);
    work.update(|view, window, cx| {
        view.open_document(fixture.root.join("README.md"), cx);
        view.focus_editor(window, cx);
    });
    work.open_popup();
    work.press("3");
    work.draw();
    let socket = hook.wait_until_running();
    work.draw();
    work.read(|view| {
        assert!(view.popup.is_none());
        assert_eq!(view.vcs_sync_operation(), Some(SyncOperation::Pull));
        let activity = view.git.state.activity.as_ref().unwrap();
        assert_eq!(activity.title, "Pull");
        assert!(activity.cancellable);
        assert!(
            ActionId::CancelGitOperation
                .spec()
                .enabled(&view.action_context(), true)
        );
    });
    drop(socket);
    work.drain_git();
    assert_eq!(
        fixture.git(&["show", "-s", "--format=%P", "HEAD"]),
        format!("{local} {upstream}")
    );
    work.read(|view| {
        assert_eq!(view.vcs_sync_operation(), None);
        assert_eq!(view.vcs_status_text().as_deref(), Some("Project updated"));
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.buffer.as_ref().unwrap().to_string(), "upstream\n");
    });
}

#[gpui::test]
fn show_history_targets_the_tree_selection_when_the_tree_has_focus(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let selected = fixture.commit_file("selected.txt", "selected\n");
    fixture.commit_file("active.txt", "active\n");
    fixture.trust(&fixture.root);
    let path = fixture.root.join("selected.txt");
    let mut work = Workbench::new(&fixture, cx);
    work.update(|view, window, cx| {
        view.lsp_environment.path = fixture.path_env.clone();
        view.open_project(fixture.root.clone(), cx);
        view.begin_folder_trust(fixture.support.clone(), cx);
        view.show_tool_window(ToolWindowId::Project, window, cx);
        view.open_document(fixture.root.join("active.txt"), cx);
    });
    work.drain_git();
    work.update(|view, window, cx| {
        view.project.as_ref().unwrap().update(cx, |tree, cx| {
            tree.state.select(tree.state.key_for_path(&path).unwrap());
            cx.notify();
        });
        view.focus_region(FocusRegion::Tree, window, cx);
    });
    work.open_popup();
    work.press("7");
    work.draw();
    work.drain_git();
    work.read(|view| {
        let model = &view.git.history.tab.as_ref().unwrap().model;
        assert_eq!(model.scope, Scope::File(path));
        assert_eq!(model.rows.len(), 1);
        assert_eq!(model.rows[0].commit.oid, selected);
    });
}

#[gpui::test]
fn the_popup_scenes_reach_ready(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.commit_file("README.md", "# Atlas Web\n");
    fixture.trust(&fixture.root);
    let mut work = Workbench::new(&fixture, cx);
    for appearance in [Appearance::Dark, Appearance::Light] {
        work.visual
            .update(|_, cx| cx.set_global(ThemeAdapter::new(appearance)));
        for kind in [GitScene::VcsOperations, GitScene::VcsOperationsFiltered] {
            work.update(|view, window, cx| {
                view.lsp_environment.path = fixture.path_env.clone();
                view.arrange_git_scene(kind, &fixture.root, &fixture.support, window, cx);
            });
            work.drain_git();
            for _ in 0..8 {
                if work.read(|view| view.git_scene_ready(kind)) {
                    break;
                }
                work.update(|view, window, cx| {
                    view.advance_git_scene(kind, &fixture.root, window, cx)
                });
                work.draw();
            }
            assert!(
                work.read(|view| view.git_scene_ready(kind)),
                "{kind:?} in {appearance:?}"
            );
            if kind == GitScene::VcsOperations {
                assert!(work.visual.debug_bounds("vcs-operation-9").is_some());
                assert!(!work.read(|view| view.popup.as_ref().unwrap().state.items[8].enabled));
            } else {
                assert_eq!(work.visible_actions(), [ActionId::StashChanges]);
            }
            work.press("escape");
        }
    }
}

#[gpui::test]
fn cancelling_pull_reaps_a_running_merge_hook(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.commit_file("README.md", "base\n");
    fixture.bare_remote();
    fixture.git(&["push", "-u", "origin", "main"]);
    fixture.git(&["switch", "-c", "advance"]);
    fixture.commit_file("README.md", "upstream\n");
    fixture.git(&["push", "origin", "HEAD:main"]);
    fixture.git(&["switch", "main"]);
    let hook = fixture.sleeping_hook("post-merge");
    let mut work = Workbench::new(&fixture, cx);
    work.update(|view, _, cx| view.start_vcs_sync(SyncOperation::Pull, cx));
    let socket = hook.wait_until_running();
    work.draw();
    work.update(|view, _, cx| view.request_cancel_vcs_sync(cx));
    work.drain_git();
    crate::git_test_support::assert_hook_stopped(socket, "cancelling Pull");
}

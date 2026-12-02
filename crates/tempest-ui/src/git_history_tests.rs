use std::{fs, os::unix::fs::symlink, path::Path};

use gpui::{
    Entity, EntityInputHandler, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent,
    TestAppContext, VisualTestContext,
};
use tempest_text::{Selection, SelectionSet};

use crate::{
    foundation::Foundation,
    git_test_support::Fixture,
    git_tests::mount,
    state::{
        actions::ActionId,
        git_history::{Entry, Scope},
        git_view::{DiffBase, short_oid},
        git_window::Tab,
        scenes::GitScene,
        theme::Appearance,
    },
    theme_adapter::ThemeAdapter,
    tree::TreeScene,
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

    fn update<R>(
        &mut self,
        f: impl FnOnce(&mut Foundation, &mut gpui::Window, &mut gpui::Context<Foundation>) -> R,
    ) -> R {
        self.visual
            .update(|window, cx| self.owner.update(cx, |view, cx| f(view, window, cx)))
    }

    fn draw(&mut self) {
        self.visual.run_until_parked();
        self.visual.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
    }

    fn ready_repository(&mut self) {
        self.visual.run_until_parked();
        self.owner.read_with(&self.visual, |view, _| {
            view.git.session.as_ref().unwrap().drain()
        });
        self.draw();
    }

    fn open_project(&mut self, fixture: &Fixture, root: &Path) {
        fixture.trust(root);
        self.update(|view, _, cx| {
            view.lsp_environment.path = fixture.path_env.clone();
            view.open_project(root.to_owned(), cx);
            view.begin_folder_trust(fixture.support.clone(), cx);
        });
        self.ready_repository();
    }

    fn open_document(&mut self, path: &Path) {
        self.update(|view, window, cx| {
            view.open_document(path.to_owned(), cx);
            view.focus_editor(window, cx);
        });
        self.draw();
    }

    fn select_line(&mut self, line: usize) -> usize {
        self.update(|view, _, cx| {
            let doc = view
                .documents
                .get_mut(view.documents.active.unwrap())
                .unwrap();
            let buffer = doc.buffer.as_ref().unwrap();
            let anchor = buffer.line_to_byte(line);
            doc.selections = SelectionSet {
                selections: vec![Selection {
                    anchor,
                    head: buffer.line_to_byte(line + 1),
                }],
            };
            cx.notify();
            anchor
        })
    }

    fn click(&mut self, selector: &'static str, count: usize) {
        let position = self
            .visual
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("no bounds for {selector}"))
            .center();
        self.visual.simulate_event(MouseDownEvent {
            button: MouseButton::Left,
            position,
            modifiers: Modifiers::default(),
            click_count: count,
            first_mouse: false,
        });
        self.visual.simulate_event(MouseUpEvent {
            button: MouseButton::Left,
            position,
            modifiers: Modifiers::default(),
            click_count: count,
        });
        self.draw();
    }

    fn editor_menu(&mut self, byte: usize) {
        self.update(|view, _, cx| {
            let (_, bounds) = view.input.bounds.unwrap();
            view.request_editor_menu(byte, bounds.center(), cx);
        });
        self.draw();
    }

    fn open_git_submenu(&mut self) {
        self.update(|view, _, cx| view.arrange_git_submenu(cx));
        self.draw();
        assert!(
            self.owner
                .read_with(&self.visual, |view, _| view.git_submenu_painted())
        );
    }

    fn show(&mut self, scope: Scope) {
        self.update(|view, window, cx| view.show_git_history(scope, None, window, cx));
        self.draw();
    }

    fn history<R>(&self, read: impl FnOnce(&crate::state::git_history::HistoryModel) -> R) -> R {
        self.owner.read_with(&self.visual, |view, _| {
            assert!(view.git_tab_showing(Tab::History));
            let tab = view.git.history.tab.as_ref().unwrap();
            assert!(!tab.model.loading);
            read(&tab.model)
        })
    }
}

#[gpui::test]
fn show_history_for_selection_uses_the_unsaved_buffer(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let before = fixture.commit_file("cache.txt", "header\nold cache\nother\n");
    let selected = fixture.commit_file("cache.txt", "header\nnew cache\nother\n");
    let unrelated = fixture.commit_file("cache.txt", "header\nnew cache\nunrelated change\n");
    let path = fixture.root.join("cache.txt");
    let mut work = Workbench::new(&fixture, cx);
    work.open_document(&path);
    for line in [1, 3] {
        if line == 3 {
            work.update(|view, window, cx| {
                view.replace_text_in_range(Some(0..0), "unsaved one\nunsaved two\n", window, cx);
                assert!(view.documents.active().unwrap().dirty);
            });
        }
        let byte = work.select_line(line);
        work.editor_menu(byte);
        work.open_git_submenu();
        work.click("menu-row-1-1", 1);
        work.history(|model| {
            assert_eq!(
                model.title,
                format!("History: cache.txt (lines {}–{})", line + 1, line + 1)
            );
            let commits: Vec<_> = model
                .rows
                .iter()
                .map(|row| row.commit.oid.as_str())
                .collect();
            assert_eq!(commits, [selected.as_str(), before.as_str()]);
            assert!(!commits.contains(&unrelated.as_str()));
            assert!(!model.uncommitted);
        });
        work.update(|view, window, cx| view.focus_editor(window, cx));
    }
}

#[gpui::test]
fn a_new_request_replaces_the_history_tab(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.commit_file("one.txt", "first\n");
    let second = fixture.commit_file("two.txt", "second\n");
    let mut work = Workbench::new(&fixture, cx);
    work.update(|view, window, cx| {
        view.show_git_history(Scope::File(fixture.root.join("one.txt")), None, window, cx);
        let old = view.git.history.tab.as_ref().unwrap().read.clone().unwrap();
        view.show_git_history(Scope::File(fixture.root.join("two.txt")), None, window, cx);
        assert!(old.is_cancelled());
    });
    work.draw();
    work.history(|model| {
        assert_eq!(model.title, "History: two.txt");
        assert_eq!(model.rows.len(), 1);
        assert_eq!(model.rows[0].commit.oid, second);
    });
    work.click("git-history-close", 1);
    work.owner.read_with(&work.visual, |view, _| {
        assert!(view.git.history.tab.is_none());
        assert!(view.git_tab_showing(Tab::Log));
    });
}

#[gpui::test]
fn closing_the_tab_cancels_the_page_in_flight(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.commit_file("cache.txt", "cache\n");
    let mut work = Workbench::new(&fixture, cx);
    work.update(|view, window, cx| {
        view.show_git_history(
            Scope::File(fixture.root.join("cache.txt")),
            None,
            window,
            cx,
        );
        let tab = view.git.history.tab.as_ref().unwrap();
        assert!(tab.model.loading);
        let cancel = tab.read.clone().unwrap();
        assert!(!cancel.is_cancelled());
        view.close_git_history(cx);
        assert!(cancel.is_cancelled());
    });
    work.draw();
    work.owner.read_with(&work.visual, |view, _| {
        assert!(view.git.history.tab.is_none());
        assert!(view.git_tab_showing(Tab::Log));
    });
}

#[gpui::test]
fn double_click_opens_the_revision_diff_of_that_file(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let common = "unchanged context\n".repeat(20);
    let before = fixture.commit_file("old.txt", &format!("original\n{common}"));
    fixture.git(&["mv", "old.txt", "new.txt"]);
    let path = fixture.root.join("new.txt");
    fs::write(&path, format!("edited\n{common}")).unwrap();
    fixture.git(&["add", "new.txt"]);
    fixture.git(&["commit", "-m", "Rename and edit the file"]);
    let after = fixture.git(&["rev-parse", "HEAD"]);
    let mut work = Workbench::new(&fixture, cx);
    for selection in [false, true] {
        if selection {
            work.open_document(&path);
            work.select_line(0);
            work.update(|view, window, cx| view.run_git_history_action(true, window, cx));
            work.draw();
        } else {
            work.show(Scope::File(path.clone()));
        }
        assert_eq!(
            work.history(|model| model.rows[0].previous_path.clone()),
            Some("old.txt".into())
        );
        assert!(
            work.visual
                .debug_bounds("git-history-previous-path-0:old.txt")
                .is_some()
        );
        work.click("git-history-row-0", 2);
        work.owner.read_with(&work.visual, |view, _| {
            let tab = view.documents.active().unwrap().diff().unwrap();
            assert_eq!(tab.path, path);
            assert!(matches!(tab.base, DiffBase::Revisions(_)));
            assert_eq!(
                tab.revision_label,
                Some(format!("{} ↔ {}", short_oid(&before), short_oid(&after)))
            );
            let data = tab.content.as_ref().unwrap().as_ref().unwrap();
            assert_eq!(data.left.line(0), "original");
            assert_eq!(data.right.line(0), "edited");
        });
    }
}

#[gpui::test]
fn the_uncommitted_row_opens_the_head_worktree_diff(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.commit_file("cache.txt", "committed\n");
    let path = fixture.root.join("cache.txt");
    let mut work = Workbench::new(&fixture, cx);
    work.open_document(&path);
    work.update(|view, window, cx| {
        let end = "committed\n".len();
        view.replace_text_in_range(Some(end..end), "new line\n", window, cx);
    });
    work.select_line(1);
    work.update(|view, window, cx| view.run_git_history_action(true, window, cx));
    work.draw();
    work.history(|model| {
        assert!(matches!(model.entry(0), Some(Entry::Uncommitted)));
        assert!(model.rows.is_empty());
    });
    assert!(
        work.visual
            .debug_bounds("git-history-message:The selected lines are not committed yet")
            .is_some()
    );
    work.click("git-history-row-0", 2);
    work.owner.read_with(&work.visual, |view, _| {
        let tab = view.documents.active().unwrap().diff().unwrap();
        assert_eq!(tab.base, DiffBase::HeadVsWorktree);
        let data = tab.content.as_ref().unwrap().as_ref().unwrap();
        assert_eq!(data.right.line(1), "new line");
    });
    assert_eq!(fs::read_to_string(path).unwrap(), "committed\n");
}

#[gpui::test]
fn a_filtered_file_has_path_history_but_no_selection_history(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.commit_file("cache.txt", "stored\n");
    fs::write(
        fixture.root.join(".gitattributes"),
        "cache.txt filter=codec\n",
    )
    .unwrap();
    let mut work = Workbench::new(&fixture, cx);
    let path = fixture.root.join("cache.txt");
    work.show(Scope::File(path.clone()));
    work.history(|model| assert_eq!(model.rows.len(), 1));
    work.show(Scope::Folder(fixture.root.clone()));
    work.history(|model| assert_eq!(model.rows.len(), 1));
    work.update(|view, window, cx| {
        view.show_git_history(
            Scope::Lines {
                path,
                start: 1,
                end: 1,
            },
            Some(b"stored\n".to_vec()),
            window,
            cx,
        );
    });
    work.draw();
    assert!(
        work.visual
            .debug_bounds("git-history-message:Changes unavailable for filtered files")
            .is_some()
    );
    work.history(|model| assert!(model.is_empty()));
}

#[gpui::test]
fn the_title_is_project_relative_through_a_symlinked_root(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.commit_file("cache.txt", "cache\n");
    let alias = fixture.root.with_file_name("alias");
    symlink(&fixture.root, &alias).unwrap();
    let mut work = Workbench::new(&fixture, cx);
    work.open_project(&fixture, &alias);
    work.open_document(&alias.join("cache.txt"));
    work.update(|view, window, cx| view.run_git_history_action(false, window, cx));
    work.draw();
    work.history(|model| {
        assert_eq!(model.title, "History: cache.txt");
        assert_eq!(model.rows.len(), 1);
    });
}

#[gpui::test]
fn a_subfolder_project_shows_paths_outside_it_worktree_relative(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let web = fixture.root.join("web");
    fs::create_dir(&web).unwrap();
    fixture.commit_file("old.txt", "contents\n");
    fixture.git(&["mv", "old.txt", "web/new.txt"]);
    fixture.git(&["commit", "-m", "Move into the project"]);
    let mut work = Workbench::new(&fixture, cx);
    work.open_project(&fixture, &web);
    work.show(Scope::File(web.join("new.txt")));
    work.history(|model| assert_eq!(model.title, "History: new.txt"));
    work.owner.read_with(&work.visual, |view, _| {
        let row = &view.git.history.tab.as_ref().unwrap().model.rows[0];
        let previous = row.previous_path.as_deref().unwrap();
        assert_eq!(
            view.git_display_path(&fixture.root, previous),
            Path::new("old.txt")
        );
    });
    assert!(
        work.visual
            .debug_bounds("git-history-previous-path-0:old.txt")
            .is_some()
    );
    work.show(Scope::File(fixture.root.join("old.txt")));
    work.history(|model| assert_eq!(model.title, "History: old.txt"));
}

#[gpui::test]
fn the_editor_menu_gets_a_git_submenu_after_local_history(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.commit_file("cache.txt", "cache\n");
    let mut work = Workbench::new(&fixture, cx);
    work.open_project(&fixture, &fixture.root);
    work.open_document(&fixture.root.join("cache.txt"));
    work.editor_menu(0);
    work.owner.read_with(&work.visual, |view, _| {
        let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
        let index = |label| {
            rows.iter()
                .position(|row| row.label.as_deref() == Some(label))
                .unwrap()
        };
        assert!(index("Local History") < index("Git"));
        let actions = &rows[index("Git")].children;
        assert_eq!(actions[0].action, Some(ActionId::GitShowHistory));
        assert!(actions[0].enabled);
        assert_eq!(
            actions[1].action,
            Some(ActionId::GitShowHistoryForSelection)
        );
        assert!(!actions[1].enabled);
    });
}

#[gpui::test]
fn show_history_from_the_tree_targets_the_clicked_row(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.root.join("src/session")).unwrap();
    let store = fixture.commit_file("src/session/store.ts", "export {};\n");
    fixture.commit_file("active.txt", "active\n");
    let mut work = Workbench::new(&fixture, cx);
    work.open_project(&fixture, &fixture.root);
    work.open_document(&fixture.root.join("active.txt"));
    work.update(|view, window, cx| {
        view.show_tool_window(crate::state::dock::ToolWindowId::Project, window, cx);
        view.arrange_tree(TreeScene::Main, cx);
    });
    work.draw();
    for relative in ["src/session/store.ts", "src/session"] {
        let path = fixture.root.join(relative);
        work.update(|view, _, cx| {
            assert!(
                view.project
                    .as_ref()
                    .unwrap()
                    .update(cx, |tree, cx| tree.request_context_path(&path, cx))
            );
        });
        work.draw();
        work.open_git_submenu();
        work.click("menu-row-1-0", 1);
        work.history(|model| {
            assert_eq!(model.title, format!("History: {relative}"));
            assert_eq!(model.rows.len(), 1);
            assert_eq!(model.rows[0].commit.oid, store);
            assert_eq!(
                model.scope,
                if relative.ends_with(".ts") {
                    Scope::File(path)
                } else {
                    Scope::Folder(path)
                }
            );
        });
    }
}

#[gpui::test]
fn the_history_and_menu_scenes_reach_ready(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.root.join("src/session")).unwrap();
    fixture.commit_file("src/session/store.ts", "export {};\n");
    fixture.commit_file("src/session/read.ts", "export const read = true;\n");
    fixture.git(&["mv", "src/session/read.ts", "src/session/lookup.ts"]);
    fixture.git(&["commit", "-m", "Rename the lookup"]);
    let cache = "const a = 1;\nconst b = 2;\nconst c = 3;\nconst d = 4;\nconst e = 5;\n";
    fixture.commit_file("src/cache.ts", cache);
    fs::write(
        fixture.root.join("src/cache.ts"),
        format!("{cache}// work in progress\n"),
    )
    .unwrap();
    fixture.trust(&fixture.root);
    let mut work = Workbench::new(&fixture, cx);
    for appearance in [Appearance::Dark, Appearance::Light] {
        work.visual
            .update(|_, cx| cx.set_global(ThemeAdapter::new(appearance)));
        for kind in [
            GitScene::HistoryFile,
            GitScene::HistorySelection,
            GitScene::EditorMenuGit,
            GitScene::TreeMenuGit,
        ] {
            work.update(|view, window, cx| {
                view.lsp_environment.path = fixture.path_env.clone();
                view.arrange_git_scene(kind, &fixture.root, &fixture.support, window, cx);
            });
            work.ready_repository();
            for _ in 0..12 {
                work.update(|view, window, cx| {
                    view.advance_git_scene(kind, &fixture.root, window, cx)
                });
                work.draw();
                if work
                    .owner
                    .read_with(&work.visual, |view, _| view.git_scene_ready(kind))
                {
                    break;
                }
            }
            work.owner.read_with(&work.visual, |view, cx| {
                assert!(
                    view.git_scene_ready(kind),
                    "{kind:?} was not ready in {appearance:?}"
                );
                if kind == GitScene::TreeMenuGit {
                    assert!(view.tree_scene_ready(cx));
                }
            });
            let selector = match kind {
                GitScene::HistoryFile => "git-history-previous-path-0:src/session/read.ts",
                GitScene::HistorySelection => "git-history-row-0",
                _ => "menu-row-1-0",
            };
            assert!(work.visual.debug_bounds(selector).is_some());
        }
    }
}

#[gpui::test]
fn history_pages_stay_on_the_original_head_and_selection_mapping(cx: &mut TestAppContext) {
    use crate::state::git_history::{PATH_PAGE, RANGE_PAGE};

    let fixture = Fixture::new();
    let mut oids = Vec::new();
    for i in 0..=PATH_PAGE {
        oids.push(fixture.commit_file("cache.txt", &format!("value {i}\n")));
    }
    let path = fixture.root.join("cache.txt");
    let mut work = Workbench::new(&fixture, cx);
    for (scope, page) in [
        (Scope::File(path.clone()), PATH_PAGE),
        (Scope::Folder(fixture.root.clone()), PATH_PAGE),
        (
            Scope::Lines {
                path: path.clone(),
                start: 1,
                end: 1,
            },
            RANGE_PAGE,
        ),
    ] {
        fixture.git(&["reset", "--hard", oids.last().unwrap()]);
        let contents = fs::read(&path).unwrap();
        work.update(|view, window, cx| view.show_git_history(scope, Some(contents), window, cx));
        work.draw();
        work.history(|model| assert_eq!(model.fetched, page));

        fixture.commit_file("cache.txt", "replacement at HEAD\n");
        work.update(|view, _, cx| view.load_git_history(cx));
        work.draw();
        work.history(|model| {
            let actual: Vec<_> = model.rows.iter().map(|row| &row.commit.oid).collect();
            let expected: Vec<_> = oids.iter().rev().take(page * 2).collect();
            assert_eq!(
                actual.len(),
                expected.len(),
                "the next page lost or repeated a commit"
            );
            assert!(
                actual == expected,
                "the next page drifted away from the original HEAD"
            );
        });
    }
}

#[gpui::test]
fn hiding_history_cancels_a_page_and_prevents_hidden_requests(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.commit_file("cache.txt", "cache\n");
    let mut work = Workbench::new(&fixture, cx);
    for switch_tab in [true, false] {
        let cancel = work.update(|view, window, cx| {
            view.show_git_history(
                Scope::File(fixture.root.join("cache.txt")),
                None,
                window,
                cx,
            );
            let cancel = view.git.history.tab.as_ref().unwrap().read.clone().unwrap();
            if switch_tab {
                view.show_git_tab(Tab::Log, window, cx);
            } else {
                view.hide_tool_window(window, cx);
            }
            cancel
        });
        work.visual.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
        assert!(cancel.is_cancelled(), "History kept reading while hidden");
        work.draw();
        work.update(|view, _, cx| {
            view.load_git_history(cx);
            assert!(view.git.history.tab.as_ref().unwrap().read.is_none());
        });
    }
}

use crate::{
    actions,
    foundation::Foundation,
    git_gutter_tests::click,
    project_switch::{self, build_welcome_root},
    state::{dock::ToolWindowId, recent_projects::Store, theme::Appearance},
    theme_adapter::{ThemeAdapter, length},
};
use gpui::{
    ClipboardItem, Entity, EntityInputHandler, TestAppContext, VisualTestContext, WindowHandle,
    size,
};
use gpui_component::Root;
use std::{
    fs,
    path::{Path, PathBuf},
};

struct Workbench {
    _temp: tempfile::TempDir,
    support: PathBuf,
    window: WindowHandle<Root>,
    visual: VisualTestContext,
}

impl Workbench {
    fn new(cx: &mut TestAppContext, names: &[&str]) -> Self {
        cx.executor().allow_parking();
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let support = root.join("support");
        let mut store = Store::load(support.clone());
        for name in names {
            let path = root.join(name);
            fs::create_dir_all(&path).unwrap();
            store.record(&path).unwrap();
        }
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
            app.bind_keys(actions::key_bindings(app));
            project_switch::install_for_launch(support.clone(), None, |_| {}, app);
        });
        let window = cx.add_window(|window, cx| {
            let view = build_welcome_root(window, cx, support.clone(), Ok(Default::default()));
            window.activate_window();
            Root::new(view, window, cx)
        });
        let visual = VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        Self {
            _temp: temp,
            support,
            window,
            visual,
        }
    }

    fn view(&mut self) -> Entity<Foundation> {
        self.window
            .root(&mut self.visual)
            .unwrap()
            .read_with(&self.visual, |root, _| {
                root.view().clone().downcast::<Foundation>().unwrap()
            })
    }

    fn path(&self, name: &str) -> PathBuf {
        self.support.parent().unwrap().join(name)
    }

    fn click(&mut self, selector: &'static str) {
        let point = self.visual.debug_bounds(selector).unwrap().center();
        click(&mut self.visual, point);
        self.visual.run_until_parked();
    }

    fn assert_project(&mut self, project: &Path) {
        self.view().read_with(&self.visual, |view, cx| {
            assert_eq!(view.project_root.as_deref(), Some(project));
            assert_eq!(cx.windows().len(), 1);
        });
        assert!(self.visual.debug_bounds("welcome").is_none());
    }

    fn keys(&mut self, keys: &str) {
        self.visual.simulate_keystrokes(keys);
        self.visual.run_until_parked();
    }

    fn input(&mut self, text: &str) {
        self.visual.simulate_input(text);
        self.visual.run_until_parked();
    }

    fn mark(&mut self, text: &str) {
        let view = self.view();
        self.visual.update(|window, app| {
            view.update(app, |view, cx| {
                view.replace_and_mark_text_in_range(None, text, None, window, cx);
                let range = view.marked_text_range(window, cx).unwrap();
                assert_eq!(range.end - range.start, text.encode_utf16().count());
            });
        });
        self.visual.run_until_parked();
        self.visual.update(|window, app| {
            view.update(app, |view, cx| {
                let mark = view.marked_text_range(window, cx).unwrap();
                let field = view.input.line_bounds.unwrap();
                let candidate = view.bounds_for_range(mark, field, window, cx).unwrap();
                assert_eq!(candidate.origin.y, field.origin.y);
                assert!(candidate.size.width > gpui::Pixels::ZERO);
            });
        });
    }

    fn assert_query(&mut self, committed: &str, visible: &str, marked: bool) {
        self.view().read_with(&self.visual, |view, _| {
            let query = &view.welcome.as_ref().unwrap().state.query;
            assert_eq!(query.buffer.serialize(), committed);
            assert_eq!(query.text(), visible);
            assert_eq!(query.composition().is_some(), marked);
        });
    }

    fn visible_names(&mut self) -> Vec<String> {
        self.view().read_with(&self.visual, |view, cx| {
            view.welcome
                .as_ref()
                .unwrap()
                .rows(cx)
                .into_iter()
                .map(|row| row.name)
                .collect()
        })
    }
}

#[gpui::test]
fn a_projectless_window_shows_the_welcome_screen(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx, &["project"]);
    work.view()
        .read_with(&work.visual, |view, _| assert!(view.welcome_visible()));
    assert!(work.visual.debug_bounds("welcome-projects").is_some());
    assert!(work.visual.debug_bounds("editor-column").is_none());
    assert!(work.visual.debug_bounds("stripe-right").is_none());
}

#[gpui::test]
fn recent_projects_are_listed_newest_first_up_to_fifty(cx: &mut TestAppContext) {
    let names: Vec<_> = (0..52).map(|i| format!("project-{i}")).collect();
    let mut work = Workbench::new(cx, &names.iter().map(String::as_str).collect::<Vec<_>>());
    work.view().read_with(&work.visual, |view, cx| {
        let rows = view.welcome.as_ref().unwrap().rows(cx);
        assert_eq!(
            rows.into_iter().map(|row| row.name).collect::<Vec<_>>(),
            names[2..].iter().rev().cloned().collect::<Vec<_>>()
        );
    });
}

#[gpui::test]
fn choosing_a_recent_project_opens_it_in_the_window(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx, &["project"]);
    work.click("welcome-row-0");
    work.assert_project(&work.path("project"));
}

#[gpui::test]
fn an_empty_store_shows_no_recent_projects(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx, &[]);
    assert!(work.visual.debug_bounds("welcome-empty").is_some());
    assert!(work.visual.debug_bounds("welcome-projects").is_none());
    assert_eq!(
        work.view().read_with(&work.visual, |view, _| view
            .welcome
            .as_ref()
            .unwrap()
            .state
            .empty_message(false)),
        "No recent projects"
    );
    assert!(work.visual.debug_bounds("welcome-open-folder").is_some());
    assert!(work.visual.debug_bounds("welcome-clone").is_some());
}

#[gpui::test]
fn a_missing_recent_folder_is_pruned_with_a_notice(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx, &["missing"]);
    fs::remove_dir(work.path("missing")).unwrap();
    work.click("welcome-row-0");
    work.view().read_with(&work.visual, |view, cx| {
        assert!(view.dialog.is_some());
        assert!(project_switch::recent_projects(cx).is_empty());
    });
    assert!(Store::load(work.support.clone()).paths().is_empty());
}

#[gpui::test]
fn open_folder_and_clone_are_enabled_without_a_project(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx, &["project"]);
    work.click("welcome-clone");
    assert!(work.visual.debug_bounds("clone-dialog").is_some());
    work.visual.simulate_keystrokes("escape");
    work.visual.run_until_parked();
    work.click("welcome-open-folder");
    assert!(cx.did_prompt_for_paths());
    let project = work.path("project");
    cx.simulate_path_prompt_response(|options| {
        assert!(options.directories && !options.files);
        Some(vec![project.clone()])
    });
    work.visual.run_until_parked();
    work.assert_project(&project);
}

#[gpui::test]
fn settings_opens_in_a_tab_and_closing_it_returns_to_welcome(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx, &[]);
    work.click("welcome-settings");
    let view = work.view();
    let id = view.read_with(&work.visual, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.path, work.support.join("settings.json"));
        doc.id
    });
    assert!(work.visual.debug_bounds("welcome").is_none());
    assert!(work.visual.debug_bounds("editor-column").is_some());
    assert!(work.visual.debug_bounds("stripe-right").is_none());
    view.update(&mut work.visual, |view, cx| view.close_document(id, cx));
    work.visual.run_until_parked();
    assert!(work.visual.debug_bounds("welcome").is_some());
}

#[gpui::test]
fn the_keymap_link_opens_the_keymap_file(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx, &[]);
    work.click("welcome-keymap");
    work.view().read_with(&work.visual, |view, _| {
        assert_eq!(
            view.documents.active().unwrap().path,
            work.support.join("keymap.json")
        );
    });
}

#[gpui::test]
fn a_folder_opened_through_a_symlink_is_listed_once(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx, &["code/project"]);
    let project = work.path("code/project");
    let alias = work.path("alias");
    std::os::unix::fs::symlink(work.path("code"), &alias).unwrap();
    work.click("welcome-open-folder");
    cx.simulate_path_prompt_response(|_| Some(vec![alias.join("project")]));
    work.visual.run_until_parked();
    work.assert_project(&project);
    assert_eq!(Store::load(work.support.clone()).paths(), [project.clone()]);
    assert_eq!(
        crate::state::recent_projects::parts(&project, Some(&work.path(""))),
        ("project".into(), Some("~/code".into())),
    );
}

#[gpui::test]
fn the_list_renders_only_its_visible_rows(cx: &mut TestAppContext) {
    let names: Vec<_> = (0..50).map(|i| format!("project-{i}")).collect();
    let mut work = Workbench::new(cx, &names.iter().map(String::as_str).collect::<Vec<_>>());
    work.visual
        .simulate_resize(size(length(720.), length(440.)));
    work.visual.run_until_parked();
    let list = work.visual.debug_bounds("welcome-projects").unwrap();
    let first = work.visual.debug_bounds("welcome-row-0").unwrap();
    assert_eq!(first.size.width, list.size.width);
    assert!(work.visual.debug_bounds("welcome-row-49").is_none());
}

#[gpui::test]
fn tool_window_keys_do_nothing_on_the_welcome_screen(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx, &[]);
    let view = work.view();
    let before = view.read_with(&work.visual, |view, _| view.dock_layout());
    work.visual
        .simulate_keystrokes("cmd-1 cmd-4 alt-f12 cmd-8 shift-escape ctrl-alt-left ctrl-alt-up");
    cx.dispatch_action(work.window.into(), actions::HideAllToolWindows);
    cx.dispatch_action(work.window.into(), actions::MaximizeToolWindow);
    work.visual.run_until_parked();
    view.read_with(&work.visual, |view, _| {
        assert_eq!(view.dock_layout(), before);
        assert!(!view.dock.showing(ToolWindowId::Terminal));
        assert!(view.terminal.is_none());
    });
}

#[gpui::test]
fn the_welcome_screen_neither_reads_nor_writes_a_layout(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx, &[]);
    work.view().update(cx, |view, cx| {
        assert!(view.dock_persistence.is_none());
        view.mark_dock_layout_dirty(cx);
        view.flush_dock_layout();
        assert!(view.dock_persistence.is_none());
    });
    assert!(!work.support.join("layout").exists());
}

#[gpui::test]
fn the_search_field_marks_telex_text(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx, &["project tiếng", "project other", "tiếng"]);
    work.input("project ");
    work.mark("tiếng");
    work.assert_query("project ", "project tiếng", true);
    assert_eq!(work.visible_names(), ["project tiếng"]);
}

#[gpui::test]
fn enter_while_composing_commits_the_mark_and_does_not_open_a_project(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx, &["tiếng"]);
    work.mark("tiếng");
    work.keys("enter");
    work.assert_query("tiếng", "tiếng", false);
    assert!(work.visual.debug_bounds("welcome").is_some());
    work.keys("enter");
    work.assert_project(&work.path("tiếng"));
}

#[gpui::test]
fn enter_opens_the_selected_project(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx, &["archive", "project-old", "project-new"]);
    work.input("project");
    work.keys("down enter");
    work.assert_project(&work.path("project-old"));
}

#[gpui::test]
fn escape_while_composing_clears_only_the_mark(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx, &["project tiếng"]);
    work.input("project ");
    work.mark("tiếng");
    work.keys("escape");
    work.assert_query("project ", "project ", false);
    assert!(work.visual.debug_bounds("welcome").is_some());
}

#[gpui::test]
fn escape_clears_a_non_empty_query(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx, &["project"]);
    work.input("typo");
    work.keys("escape escape");
    work.assert_query("", "", false);
    assert_eq!(work.visible_names(), ["project"]);
}

#[gpui::test]
fn tab_commits_the_mark_before_moving_focus(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx, &["tiếng"]);
    work.mark("tiếng");
    work.keys("tab");
    work.assert_query("tiếng", "tiếng", false);
    work.view().read_with(&work.visual, |view, _| {
        assert_eq!(view.welcome.as_ref().unwrap().state.focused_link, Some(0));
        assert!(view.text_target().is_none());
    });
    work.keys("enter");
    assert!(
        cx.did_prompt_for_paths(),
        "Enter should activate Open Folder"
    );
    cx.simulate_path_prompt_response(|_| None);
    work.visual.run_until_parked();
    assert!(work.visual.debug_bounds("welcome").is_some());
}

#[gpui::test]
fn a_pasted_newline_is_flattened(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx, &[]);
    work.visual.update(|_, app| {
        app.write_to_clipboard(ClipboardItem::new_string("first\r\nsecond\nthird".into()));
    });
    work.keys("cmd-v");
    work.assert_query("first second third", "first second third", false);
}

#[gpui::test]
fn up_and_down_move_the_selection_while_the_field_has_focus(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx, &["project-old", "project-mid", "project-new"]);
    work.input("project");
    work.keys("down down up");
    work.view().read_with(&work.visual, |view, _| {
        assert!(view.welcome_search_focused());
        assert_eq!(view.welcome.as_ref().unwrap().state.selected, 1);
    });
}

#[gpui::test]
fn a_query_with_no_match_shows_no_matching_projects(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx, &["project"]);
    work.input("missing");
    assert!(work.visible_names().is_empty());
    assert!(work.visual.debug_bounds("welcome-empty").is_some());
    assert!(work.visual.debug_bounds("welcome-projects").is_none());
    work.view().read_with(&work.visual, |view, _| {
        assert_eq!(
            view.welcome.as_ref().unwrap().state.empty_message(true),
            "No matching projects"
        );
    });
    work.keys("enter");
    assert!(work.visual.debug_bounds("welcome").is_some());
}

#[gpui::test]
fn the_filter_matches_name_and_parent_case_insensitively(cx: &mut TestAppContext) {
    let names: Vec<_> = (0..49).map(|i| format!("filler-{i}")).collect();
    let mut entries = vec!["Old-Team/Tempest"];
    entries.extend(names.iter().map(String::as_str));
    let mut work = Workbench::new(cx, &entries);
    work.input("old-TEAM");
    assert_eq!(work.visible_names(), ["Tempest"]);
    work.keys("cmd-a");
    work.input("tEMPEst");
    assert_eq!(work.visible_names(), ["Tempest"]);
}

#[gpui::test]
fn a_repository_cloned_from_the_welcome_screen_opens_in_the_window(cx: &mut TestAppContext) {
    use crate::{
        git_test_support::{Fixture, WAIT},
        state::dialog::Dialog,
    };
    let mut work = Workbench::new(cx, &[]);
    let fixture = Fixture::new();
    fixture.commit_file("README.md", "# Clone me\n");
    let url = fixture.bare_remote();
    fixture.git(&["push", "--", &url, "main"]);
    let destination = fixture.root.with_file_name("remote");
    let view = work.view();
    view.update(&mut work.visual, |view, _| {
        view.lsp_environment.path = fixture.path_env.clone();
    });
    work.click("welcome-clone");
    assert!(work.visual.debug_bounds("clone-dialog").is_some());
    work.keys("cmd-a");
    work.input(&url);
    work.keys("tab cmd-a");
    work.input(destination.to_str().unwrap());
    work.keys("enter");
    view.read_with(&work.visual, |view, _| {
        if let Some(form) = &view.clone_dialog {
            form.finished.as_ref().unwrap().recv_timeout(WAIT).unwrap();
        }
    });
    work.visual.run_until_parked();
    view.read_with(&work.visual, |view, _| {
        assert!(view.project_root.is_none());
        assert!(view.dialog.as_ref().is_some_and(Dialog::is_clone_result));
    });
    work.keys("enter");
    work.assert_project(&destination);
    assert!(destination.join("README.md").is_file());
    assert_eq!(Store::load(work.support.clone()).paths(), [destination]);
}

#[gpui::test]
fn visual_finding_c1_welcome_status_has_no_project_status(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx, &["tiếng"]);
    for state in ["welcome", "welcome-search", "welcome-empty"] {
        if state == "welcome-search" {
            work.mark("tiếng");
        } else if state == "welcome-empty" {
            work = Workbench::new(&mut cx.new_app(), &[]);
        }
        assert!(work.visual.debug_bounds("statusbar").is_some());
        assert!(
            work.visual.debug_bounds("language-server-status").is_none(),
            "{state} must not show language-server or trust status"
        );
    }
}

#[gpui::test]
fn visual_finding_c2_welcome_identity_and_empty_action(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx, &[]);
    let message = work.visual.debug_bounds("welcome-empty").unwrap();
    let primary = work.visual.debug_bounds("welcome-open-folder").unwrap();
    assert!(
        message.bottom() <= primary.top() && message.center().x == primary.center().x,
        "the empty-state message must be centered above Open Folder"
    );
    let name = work
        .visual
        .debug_bounds("welcome-app-name")
        .expect("welcome must show the app name");
    let mark = work
        .visual
        .debug_bounds("welcome-mark")
        .expect("welcome must show the brand mark");
    let mark_size = work
        .visual
        .update(|_, app| length(app.global::<ThemeAdapter>().scales.metric.welcome_mark_size));
    assert_eq!(mark.size.width, mark_size);
    assert!(mark.right() < name.left());
    let version = work
        .visual
        .debug_bounds("welcome-version")
        .expect("welcome must show the crate version");
    assert!(name.bottom() <= version.top());
    assert!(version.bottom() <= message.top());
    for secondary in ["welcome-clone", "welcome-settings", "welcome-keymap"] {
        assert!(work.visual.debug_bounds(secondary).is_some());
    }
    work.click("welcome-open-folder");
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| None);
    work.visual.run_until_parked();
}

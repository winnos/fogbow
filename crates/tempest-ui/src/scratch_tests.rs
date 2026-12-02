use std::{
    fs,
    time::{Duration, Instant},
};

use gpui::{EntityInputHandler, TestAppContext};

use crate::{
    bookmarks_tests::Workbench,
    owned_popup::Owned,
    state::{
        actions::ActionId,
        dialog::Choice,
        dock::ToolWindowId,
        lsp::tests::{Fixture, runtime},
        problems_window::{ProblemNode, Tab},
    },
};

fn picker(work: &mut Workbench) {
    work.keys("shift-cmd-n");
    assert!(
        work.visual
            .debug_bounds("scratch-language-picker")
            .is_some()
    );
    work.read(|view, _| assert!(matches!(view.owned_popup(), Some(Owned::ScratchLanguage))));
}

fn create(work: &mut Workbench, query: &str) {
    picker(work);
    work.visual.simulate_input(query);
    work.keys("enter");
}

#[gpui::test]
fn creates_and_opens_persistent_scratch_files_outside_the_project(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    let config = work.read(|view, _| view.config_directory.clone().unwrap());
    let project = work.root.canonicalize().unwrap();
    create(&mut work, "Plain Text");
    let root = config.join("scratches").canonicalize().unwrap();
    assert!(!root.starts_with(project));
    let first = root.join("scratch.txt");
    work.read(|view, _| {
        assert_eq!(view.documents.active().unwrap().path, first);
        assert!(view.editor_focused());
        assert!(
            !ActionId::ToggleBookmark
                .spec()
                .enabled(&view.action_context(), true)
        );
    });
    work.visual.simulate_input("saved draft");
    work.keys("cmd-s");
    assert_eq!(fs::read_to_string(&first).unwrap(), "saved draft");

    picker(&mut work);
    work.visual.simulate_input("Plain Text");
    work.update(|_, _, _| {});
    let row = work.visual.debug_bounds("picker-row-0").unwrap().center();
    work.visual.simulate_click(row, Default::default());
    work.update(|_, _, _| {});
    let second = root.join("scratch_1.txt");
    work.read(|view, _| assert_eq!(view.documents.active().unwrap().path, second));
    assert_eq!(fs::read_to_string(&second).unwrap(), "");
    assert_eq!(fs::read_to_string(first).unwrap(), "saved draft");

    work.visual.simulate_input("unsaved draft");
    work.keys("cmd-w");
    work.read(|view, _| {
        assert_eq!(
            view.dialog.as_ref().unwrap().path.as_deref(),
            Some("Scratches/scratch_1.txt")
        );
    });
}

#[gpui::test]
fn scratch_pickers_use_virtual_labels_and_open_the_real_file(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    create(&mut work, "Plain Text");
    let path = work.read(|view, _| view.documents.active().unwrap().path.clone());
    work.read(|view, _| {
        let crumbs = view.navigation_crumbs();
        assert_eq!(
            crumbs
                .iter()
                .map(|crumb| crumb.label.as_str())
                .collect::<Vec<_>>(),
            ["Scratches", "scratch.txt"]
        );
    });
    work.update(|view, window, cx| view.open_test_subject_popup(vec![path.clone()], window, cx));
    assert_popup_label(&work);
    work.keys("escape");

    work.update(|view, window, cx| view.open_tab_switcher(true, window, cx));
    assert_popup_label(&work);
    work.keys("escape");

    work.open(&work.path.clone());
    work.update(|view, window, cx| view.open_recent_files(window, cx));
    assert_popup_label(&work);
    work.visual.simulate_input("Scratches/");
    work.update(|_, _, _| {});
    work.keys("enter");
    work.read(|view, _| assert_eq!(view.documents.active().unwrap().path, path));

    work.keys("alt-home");
    work.keys("enter");
    work.read(|view, _| {
        assert!(view.navigation_dropdown_ready());
        let state = &view.popup.as_ref().unwrap().state;
        assert_eq!(state.items.len(), 1);
        assert_eq!(state.items[0].text, "scratch.txt");
    });
}

fn assert_popup_label(work: &Workbench) {
    work.read(|view, _| {
        let popup = view.popup.as_ref().unwrap();
        assert!(
            popup
                .state
                .items
                .iter()
                .any(|row| row.text == "Scratches/scratch.txt")
        );
        assert!(
            !popup
                .state
                .items
                .iter()
                .any(|row| row.text.starts_with('/'))
        );
    });
}

#[gpui::test]
fn typescript_scratch_uses_project_server_for_diagnostics_and_completion(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let fixture = Fixture::new(false);
    let script = fs::read_to_string(&fixture.server).unwrap().replace(
        "result=dict(capabilities={})",
        "result=dict(capabilities={'completionProvider':{}})",
    ).replace(
        "    if method == 'shutdown':",
        "    if method == 'textDocument/completion':\n        send(dict(id=message['id'], result=[dict(label='scratchCompletion', kind=6)]))\n    if method == 'shutdown':",
    );
    fs::write(&fixture.server, script).unwrap();
    let mut work = Workbench::new(cx);
    let project_file = work.root.join("project.ts");
    fs::write(&project_file, "export const project = true;\n").unwrap();
    work.update(|view, _, cx| {
        view.lsp_environment = fixture.environment.clone();
        view.begin_folder_trust(fixture.temp.path().join("trust"), cx);
    });
    work.update(|view, _, cx| view.respond_dialog(Choice::Trust, cx));
    work.open(&project_file);
    wait(&mut work, |view| view.language_server_ready());
    let pid = work.read(|view, _| view.language_server_process_id().unwrap());
    create(&mut work, "TypeScript");
    let (doc_id, key) = work.read(|view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.path.file_name().unwrap(), "scratch.ts");
        (doc.id, doc.key().unwrap().clone())
    });
    work.update(|view, window, cx| {
        view.replace_text_in_range(None, "const draft = 1;\n", window, cx);
    });
    wait(&mut work, |view| {
        view.active_syntax_ready()
            && view.lsp_attached.get(&doc_id) == Some(&key)
            && view
                .documents
                .active()
                .unwrap()
                .diagnostics
                .entries
                .iter()
                .any(|entry| entry.message == "real framed diagnostic")
    });
    work.update(|view, window, cx| {
        view.show_tool_window(ToolWindowId::Problems, window, cx);
        view.problems_window.model.tab = Tab::Project;
        view.sync_problems_window();
        view.focus_editor(window, cx);
        window.activate_window();
    });
    work.update(|view, window, cx| {
        assert!(window.is_window_active());
        assert!(view.trigger_completion(cx));
    });
    wait(&mut work, |view| {
        view.documents
            .active()
            .unwrap()
            .completion
            .showing
            .as_ref()
            .is_some_and(|list| {
                list.payload
                    .iter()
                    .any(|item| item.label == "scratchCompletion")
            })
    });
    let uri = tempest_lsp::sync::key_to_uri(&key).unwrap();
    let messages = fixture.messages();
    assert_eq!(
        messages
            .iter()
            .filter(|message| message["method"] == "initialize")
            .count(),
        1
    );
    assert!(messages.iter().any(|message| {
        message["method"] == "textDocument/didOpen"
            && message["params"]["textDocument"]["uri"].as_str() == Some(uri.as_str())
            && message["params"]["textDocument"]["languageId"] == "typescript"
    }));
    work.read(|view, _| {
        assert_eq!(view.language_server_process_id(), Some(pid));
        let tree = view.problems_window.model.tree();
        assert!(tree.rows().iter().any(|row| {
            matches!(tree.get(&row.key), Some(ProblemNode::File { label, .. }) if label == "Scratches/scratch.ts")
        }));
    });
    let mut session = None;
    work.update(|view, _, _| session = view.take_language_server_for_shutdown());
    runtime().block_on(session.unwrap().shutdown());
}

#[track_caller]
fn wait(work: &mut Workbench, ready: impl Fn(&crate::foundation::Foundation) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    while !work.read(|view, _| ready(view)) {
        assert!(
            Instant::now() < deadline,
            "scratch language work did not settle"
        );
        std::thread::sleep(Duration::from_millis(10));
        work.update(|_, _, _| {});
    }
}

fn mark(work: &mut Workbench, text: &str) {
    picker(work);
    work.update(|view, window, cx| {
        view.replace_and_mark_text_in_range(None, text, None, window, cx)
    });
}

#[gpui::test]
fn scratch_telex_shows_marked_text_in_the_filter(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    mark(&mut work, "tiếng");
    work.update(|view, window, cx| {
        let range = view.marked_text_range(window, cx).unwrap();
        assert_eq!(
            view.text_for_range(range, &mut None, window, cx).as_deref(),
            Some("tiếng")
        );
        let state = &view.popup.as_ref().unwrap().state;
        assert_eq!(state.query(), "tiếng");
        assert!(state.filtered.is_empty());
    });
    assert!(work.visual.debug_bounds("picker-input").is_some());
}

#[gpui::test]
fn scratch_telex_enter_commits_before_creating(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    mark(&mut work, "Plain Text");
    let document = work.id();
    work.keys("enter");
    work.read(|view, _| {
        assert!(view.input_composition().is_none());
        assert!(matches!(view.owned_popup(), Some(Owned::ScratchLanguage)));
        assert_eq!(view.popup.as_ref().unwrap().state.query(), "Plain Text");
        assert!(view.scratch_create.is_none());
    });
    assert_eq!(work.id(), document);
    work.keys("enter");
    assert_ne!(work.id(), document);
}

#[gpui::test]
fn scratch_telex_escape_clears_the_mark_before_closing(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    mark(&mut work, "tiếng");
    work.keys("escape");
    work.read(|view, _| {
        assert!(view.input_composition().is_none());
        assert!(matches!(view.owned_popup(), Some(Owned::ScratchLanguage)));
        assert_eq!(view.popup.as_ref().unwrap().state.query(), "");
    });
    work.keys("escape");
    work.read(|view, _| assert!(view.popup.is_none() && view.editor_focused()));
}

#[gpui::test]
fn scratch_telex_tab_keeps_the_mark_and_creates_nothing(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    let document = work.id();
    mark(&mut work, "tiếng");
    work.keys("tab");
    assert_eq!(work.id(), document);
    work.read(|view, _| {
        assert!(matches!(view.owned_popup(), Some(Owned::ScratchLanguage)));
        assert_eq!(view.input_composition().unwrap().text, "tiếng");
        assert!(view.scratch_create.is_none());
        let root = view.config_directory.as_deref().unwrap().join("scratches");
        assert!(!root.exists());
    });
}

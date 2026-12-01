use crate::{
    actions,
    refactor_test_support::{Workbench, with_server},
    state::{dialog::Choice, settings, settings_dialog::Page},
};
use gpui::TestAppContext;

fn open(work: &mut Workbench) {
    work.visual
        .dispatch_action(actions::TypeScriptServerSettings);
    work.settle();
    assert!(work.bounds("settings-dialog").is_some());
}

#[gpui::test]
fn the_page_list_switches_pages_and_escape_closes(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    open(&mut work);
    assert!(work.bounds("settings-typescript-page").is_some());
    work.click("settings-editor-group");
    assert!(work.bounds("settings-code-style").is_none());
    work.click("settings-editor-group");
    work.click("settings-code-style");
    assert!(work.bounds("settings-code-style-page").is_some());
    assert!(work.bounds("settings-typescript-page").is_none());
    work.click("settings-typescript-server");
    assert!(work.bounds("settings-typescript-page").is_some());
    work.keys("escape");
    assert!(work.read(|view, _| view.settings_dialog.is_none()));
    assert!(work.bounds("settings-dialog").is_none());
    assert!(work.read(|view, _| view.editor_focused()));
}

#[gpui::test]
fn the_restart_button_applies_the_new_limit(cx: &mut TestAppContext) {
    with_server(cx, "", |work, fixture| {
        work.update(|view, _, _| view.server_memory.override_mb = None);
        let file = work.write("memory.ts", "export const value = 1;\n");
        work.open(&file);
        work.until("TypeScript did not start", |work| {
            work.read(|view, _| view.language_server_ready())
        });
        work.update(|view, _, cx| {
            let loaded = settings::load(
                &view.settings,
                Some(r#"{"typescript.tsserver.maxMemory":6144}"#),
            );
            view.apply_settings(loaded, cx);
        });
        work.click("language-server-status");
        work.click("menu-row-0-1");
        assert!(work.bounds("settings-dialog").is_some());
        assert!(work.bounds("settings-typescript-running-limit").is_some());
        assert!(work.bounds("settings-typescript-restart-note").is_some());
        let limits = || {
            fixture
                .messages()
                .iter()
                .filter(|message| message["method"] == "initialize")
                .map(|message| {
                    message["params"]["initializationOptions"]["maxTsServerMemory"]
                        .as_u64()
                        .unwrap()
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(limits(), [4096]);
        work.click("settings-typescript-restart");
        work.until("TypeScript did not restart with the new limit", |work| {
            work.read(|view, _| {
                view.language_server_ready() && view.server_memory.running_limit_mb == Some(6144)
            })
        });
        assert_eq!(limits(), [4096, 6144]);
        open(work);
        assert!(work.bounds("settings-typescript-restart-note").is_none());
    });
}

#[gpui::test]
fn the_dialog_does_not_replace_an_open_modal(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    let path = work.write("dirty.txt", "Original\n");
    let tab = work.open(&path);
    work.keys("x");
    work.update(|view, window, cx| {
        view.request_close_targets(vec![tab], cx);
        view.open_settings_dialog(Page::TypeScriptServer, window, cx);
        assert!(view.settings_dialog.is_none());
        assert!(view.dialog.is_some());
        assert_eq!(view.close_targets.as_deref(), Some(&[tab][..]));
        view.respond_dialog(Choice::Cancel, cx);
    });
    assert!(work.bounds("settings-dialog").is_none());
    assert!(work.read(|view, _| view.documents.get(tab).unwrap().dirty));
}

#[gpui::test]
fn cmd_comma_still_opens_settings_json(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    work.update(|view, _, _| view.config_directory = Some(config.path().to_owned()));
    work.keys("cmd-,");
    let path = config.path().canonicalize().unwrap().join("settings.json");
    work.until("Cmd-comma did not open settings.json", |work| {
        work.read(|view, _| {
            view.documents.active().is_some_and(|doc| doc.path == path)
                && view.settings_dialog.is_none()
        })
    });
    assert!(path.is_file());
    let other = work.write("notes.txt", "Notes\n");
    work.open(&other);
    open(&mut work);
    work.keys("cmd-,");
    work.until(
        "Cmd-comma in the dialog did not open settings.json",
        |work| {
            work.read(|view, _| {
                view.documents.active().is_some_and(|doc| doc.path == path)
                    && view.settings_dialog.is_none()
            })
        },
    );
}

#[gpui::test]
fn a_close_prompt_closes_the_settings_dialog_first(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    let path = work.write("dirty.txt", "Original\n");
    let tab = work.open(&path);
    work.keys("x");
    open(&mut work);
    work.update(|view, _, cx| view.request_close_targets(vec![tab], cx));
    work.settle();
    assert!(work.read(|view, _| view.dialog.is_some() && view.settings_dialog.is_none()));
    assert!(work.bounds("settings-dialog").is_none());
    work.keys("escape");
    assert!(work.read(|view, _| view.dialog.is_none() && view.settings_dialog.is_none()));
    assert!(work.read(|view, _| view.documents.get(tab).unwrap().dirty));
}

#[gpui::test]
fn the_memory_notice_links_to_the_typescript_page(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    work.update(|view, _, cx| {
        view.seed_server_out_of_memory(4096, 8192);
        cx.notify();
    });
    work.settle();
    assert!(work.bounds("typescript-memory-at-cap").is_some());
    work.click("typescript-memory-settings");
    assert!(work.bounds("settings-typescript-page").is_some());
}

#[gpui::test]
fn the_footer_opens_settings_json(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    work.update(|view, _, _| view.config_directory = Some(config.path().to_owned()));
    open(&mut work);
    work.click("settings-open-json");
    let path = config.path().canonicalize().unwrap().join("settings.json");
    work.until("the footer did not open settings.json", |work| {
        work.read(|view, _| {
            view.documents.active().is_some_and(|doc| doc.path == path)
                && view.settings_dialog.is_none()
        })
    });
}

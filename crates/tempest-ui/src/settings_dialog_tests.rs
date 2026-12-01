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

const SOURCE: &str =
    "{\n  // TypeScript heap limit\n  \"typescript.tsserver.maxMemory\": 4096,\n}\n";

fn configure_memory(work: &mut Workbench, directory: &std::path::Path) -> std::path::PathBuf {
    let path = directory.join("settings.json");
    std::fs::write(&path, SOURCE).unwrap();
    work.update(|view, _, _| view.config_directory = Some(directory.to_owned()));
    path
}

fn type_memory(work: &mut Workbench, value: &str) {
    work.click("settings-memory-field");
    work.keys("home shift-end");
    work.visual.simulate_input(value);
    work.settle();
}

#[gpui::test]
fn a_valid_limit_is_written_and_the_server_is_not_restarted(cx: &mut TestAppContext) {
    with_server(cx, "", |work, fixture| {
        let config = configure_memory(work, fixture.temp.path());
        work.update(|view, _, _| view.server_memory.override_mb = None);
        let file = work.write("memory.ts", "export const value = 1;\n");
        work.open(&file);
        work.until("TypeScript did not start", |work| {
            work.read(|view, _| view.language_server_ready())
        });
        let epoch = work.read(|view, _| view.lsp_epoch);
        open(work);
        for (value, via_enter) in [("6144", true), ("8192", false)] {
            type_memory(work, value);
            if via_enter {
                work.keys("enter");
            } else {
                work.click("settings-memory-apply");
            }
            assert_eq!(
                std::fs::read_to_string(&config).unwrap(),
                SOURCE.replace("4096", value)
            );
            work.read(|view, _| {
                assert_eq!(
                    view.settings.typescript_max_memory,
                    value.parse::<u32>().unwrap()
                );
                assert_eq!(view.server_memory.running_limit_mb, Some(4096));
                assert_eq!(view.lsp_epoch, epoch);
            });
            assert!(work.bounds("settings-typescript-restart-note").is_some());
        }
        assert_eq!(
            fixture
                .messages()
                .iter()
                .filter(|m| m["method"] == "initialize")
                .count(),
            1
        );
    });
}

#[gpui::test]
fn automatic_writes_zero_and_disables_the_field(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    let path = configure_memory(&mut work, config.path());
    open(&mut work);
    work.click("settings-memory-automatic");
    work.read(|view, _| {
        let dialog = view.settings_dialog.as_ref().unwrap();
        assert!(dialog.auto);
        assert!(dialog.memory.text().is_empty());
        assert!(view.text_target().is_none());
    });
    work.mark("tiếng");
    work.click("settings-memory-apply");
    assert_eq!(
        std::fs::read_to_string(path).unwrap(),
        SOURCE.replace("4096", "0")
    );
    work.keys("escape");
    open(&mut work);
    work.read(|view, _| {
        let dialog = view.settings_dialog.as_ref().unwrap();
        assert!(dialog.auto && dialog.memory.text().is_empty());
    });
}

#[gpui::test]
fn an_invalid_limit_shows_an_error_and_writes_nothing(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    let path = configure_memory(&mut work, config.path());
    open(&mut work);
    type_memory(&mut work, "65537");
    work.click("settings-memory-apply");
    assert!(work.bounds("settings-memory-error").is_some());
    assert_eq!(
        work.read(|view, _| view.settings_dialog.as_ref().unwrap().error.clone())
            .as_deref(),
        Some("Enter a whole number of megabytes")
    );
    assert_eq!(std::fs::read_to_string(path).unwrap(), SOURCE);
}

#[gpui::test]
fn marked_text_renders_in_the_memory_field(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    open(&mut work);
    work.keys("home shift-end");
    work.mark("tiếng");
    let field = work.bounds("settings-memory-field").unwrap();
    work.read(|view, _| {
        let memory = &view.settings_dialog.as_ref().unwrap().memory;
        assert_eq!(memory.text(), "tiếng");
        assert_eq!(memory.buffer.serialize(), "4096");
        assert!(field.contains(&view.input.line_bounds.unwrap().center()));
    });
    work.update(|view, window, cx| {
        use gpui::EntityInputHandler;
        assert_eq!(view.marked_text_range(window, cx), Some(0..5));
    });
    work.visual.update(|window, cx| {
        use crate::theme_adapter::{ThemeAdapter, color, length};
        window.refresh();
        window.draw(cx).clear(cx);
        let theme = cx.global::<ThemeAdapter>();
        let scale = window.scale_factor();
        let ink = color(theme.theme.color.text_primary);
        let hairline = length(theme.scales.border.hairline);
        let hairline = gpui::Bounds::new(field.origin, gpui::size(hairline, hairline))
            .scale(scale)
            .size
            .height;
        assert!(window.painted_quads().iter().any(|quad| {
            quad.background == ink.into()
                && quad.bounds.size.height == hairline
                && quad.bounds.size.width > hairline
                && field.scale(scale).contains(&quad.bounds.center())
        }));
    });
}

#[gpui::test]
fn enter_escape_and_tab_while_composing_act_only_on_the_composition(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    let path = configure_memory(&mut work, config.path());
    open(&mut work);
    for (key, mark, committed) in [
        ("enter", "6144", "6144"),
        ("escape", "tiếng", "6144"),
        ("tab", "8192", "8192"),
    ] {
        work.keys("home shift-end");
        work.mark(mark);
        work.keys("up down");
        assert!(work.read(|view, _| view.input_composition().is_some()));
        work.click("settings-memory-apply");
        assert!(work.read(|view, _| view.input_composition().is_some()));
        work.keys(key);
        work.read(|view, _| {
            let dialog = view.settings_dialog.as_ref().unwrap();
            assert!(dialog.error.is_none());
            let target = view.text_target().unwrap();
            assert!(std::ptr::eq(target, &dialog.memory));
            assert!(target.composition().is_none());
            assert_eq!(target.buffer.serialize(), committed);
        });
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            SOURCE,
            "{key} wrote settings.json"
        );
    }
}

#[gpui::test]
fn ime_text_goes_to_the_memory_field_even_with_the_debug_console_focused_behind_it(
    cx: &mut TestAppContext,
) {
    use crate::{
        debug_panel::DebugTab,
        state::{debug::Phase, dock::ToolWindowId},
    };
    use gpui::EntityInputHandler;

    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    open(&mut work);
    work.update(|view, window, cx| {
        view.debug.controller.phase = Phase::Stopped;
        view.debug.tab = DebugTab::Console;
        view.toggle_tool_window(ToolWindowId::Debug, window, cx);
        view.focus_console_input(window, cx);
        assert!(view.debug_console_focused());
        view.replace_and_mark_text_in_range(None, "tiếng", None, window, cx);
        assert!(
            view.debug.console_input.input.composition.is_none(),
            "the console received the memory field's composition"
        );
        let memory = &view.settings_dialog.as_ref().unwrap().memory;
        assert_eq!(memory.composition().unwrap().text, "tiếng");
        assert!(std::ptr::eq(view.text_target().unwrap(), memory));
        view.replace_text_in_range(None, "tiếng", window, cx);
        assert!(view.debug.console_input.input.text().is_empty());
        assert!(
            view.settings_dialog
                .as_ref()
                .unwrap()
                .memory
                .text()
                .ends_with("tiếng")
        );
    });
}

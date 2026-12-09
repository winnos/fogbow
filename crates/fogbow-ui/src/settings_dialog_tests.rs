use crate::{
    actions,
    refactor_test_support::{Workbench, with_server},
    state::{dialog::Choice, settings, settings_dialog::Page},
    theme_adapter::{ThemeAdapter, length},
};
use gpui::{TestAppContext, size};

fn open(work: &mut Workbench) {
    work.visual
        .dispatch_action(actions::TypeScriptServerSettings);
    work.settle();
    assert!(work.bounds("settings-dialog").is_some());
}

#[gpui::test]
fn code_style_fits_at_desktop_size_and_the_dialog_resizes_with_the_window(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = style_workbench(root.path(), false, cx);
    let file = work.write("file.ts", "export {};\n");
    work.open(&file);
    work.visual
        .simulate_resize(size(length(1440.), length(900.)));
    open_code_style(&mut work);

    let dialog = work.bounds("settings-dialog").unwrap();
    assert!((f32::from(dialog.size.width) - 1036.8).abs() < 1.);
    let pane = work.bounds("settings-page-content").unwrap();
    let content = work.bounds("settings-code-style-page").unwrap();
    assert_eq!(content.top(), pane.top());
    assert!(
        content.bottom() <= pane.bottom(),
        "{content:?} exceeds {pane:?}"
    );

    work.visual
        .simulate_resize(size(length(640.), length(400.)));
    work.settle();
    let dialog = work.bounds("settings-dialog").unwrap();
    let viewport = work.visual.update(|window, _| window.viewport_size());
    assert!(dialog.left() >= length(16.) && dialog.right() <= viewport.width - length(16.));
    assert!(dialog.top() >= length(16.) && dialog.bottom() <= viewport.height - length(16.));
    let pane = work.bounds("settings-page-content").unwrap();
    let content = work.bounds("settings-code-style-page").unwrap();
    assert!(content.bottom() > pane.bottom());
}

#[gpui::test]
fn opening_a_page_low_in_the_sidebar_scrolls_its_row_into_view(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    let small = size(length(640.), length(320.));
    let assert_visible = |work: &mut Workbench, selector| {
        work.visual.update(|window, cx| {
            window.simulate_next_frame(cx);
        });
        work.settle();
        let list = work.bounds("settings-page-list").unwrap();
        let row = work.bounds(selector).unwrap();
        assert!(
            row.top() >= list.top() && row.bottom() <= list.bottom(),
            "{selector} {row:?} is outside the sidebar {list:?}"
        );
    };

    work.visual.simulate_resize(small);
    work.update(|view, window, cx| view.open_settings_dialog(Page::Debugger, window, cx));
    work.settle();
    assert_visible(&mut work, "settings-debugger");
    work.keys("escape");

    work.update(|view, window, cx| view.open_settings_dialog(Page::FileWatchers, window, cx));
    work.settle();
    assert_visible(&mut work, "settings-file-watchers");
    work.keys("escape");
    open_code_style(&mut work);
    assert_visible(&mut work, "settings-code-style");
    work.keys("escape");

    work.visual
        .simulate_resize(size(length(1440.), length(900.)));
    open_code_style(&mut work);
    work.click("settings-debugger");
    work.visual.simulate_resize(small);
    work.settle();
    assert_visible(&mut work, "settings-debugger");
}

#[gpui::test]
fn moving_the_window_preserves_the_settings_sidebar_scroll(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    work.visual
        .simulate_resize(size(length(640.), length(320.)));
    work.update(|view, window, cx| view.open_settings_dialog(Page::Debugger, window, cx));
    for _ in 0..2 {
        work.visual
            .update(|window, cx| window.simulate_next_frame(cx));
        work.settle();
    }
    assert!(work.read(|view, _| view.settings_sidebar_revealed()));

    let sidebar = work.read(|view, _| view.watcher_settings_scroll.sidebar.clone());
    sidebar.set_offset(gpui::point(length(0.), length(0.)));
    assert!(!work.read(|view, _| view.settings_sidebar_revealed()));
    let before = sidebar.offset();
    work.visual.update(|window, cx| {
        // GPUI's test platform has no origin setter. Its native move callback
        // dispatches this same notification with the content size unchanged.
        window.bounds_changed(cx);
    });
    for _ in 0..2 {
        work.visual
            .update(|window, cx| window.simulate_next_frame(cx));
        work.settle();
    }
    assert_eq!(sidebar.offset(), before);
}

#[gpui::test]
fn shrinking_the_window_keeps_the_debugger_sidebar_row_visible(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    work.visual
        .simulate_resize(size(length(640.), length(600.)));
    work.update(|view, window, cx| view.open_settings_dialog(Page::Debugger, window, cx));
    for _ in 0..2 {
        work.visual
            .update(|window, cx| window.simulate_next_frame(cx));
        work.settle();
    }
    assert!(work.read(|view, _| view.settings_sidebar_revealed()));
    let offset_before = work.read(|view, _| view.watcher_settings_scroll.sidebar.offset());
    assert_eq!(offset_before.y, length(0.));

    work.visual
        .simulate_resize(size(length(640.), length(320.)));
    for _ in 0..2 {
        work.visual
            .update(|window, cx| window.simulate_next_frame(cx));
        work.settle();
    }
    let list = work.bounds("settings-page-list").unwrap();
    let row = work.bounds("settings-debugger").unwrap();
    assert!(
        row.top() >= list.top() && row.bottom() <= list.bottom(),
        "Debugger row {row:?} is outside the resized sidebar {list:?}"
    );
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
fn the_restart_button_works_while_a_non_typescript_tab_is_active(cx: &mut TestAppContext) {
    with_server(cx, "", |work, _| {
        let file = work.write("memory.ts", "export const value = 1;\n");
        work.open(&file);
        work.until("TypeScript did not start", |work| {
            work.read(|view, _| view.language_server_ready())
        });
        let old = work.read(|view, _| view.language_server_process_id().unwrap());
        let readme = work.write("README.md", "# Readme\n");
        work.open(&readme);
        assert!(work.bounds("language-server-status").is_none());
        work.update(|view, window, cx| {
            view.open_settings_dialog(Page::TypeScriptServer, window, cx)
        });
        work.settle();
        work.click("settings-typescript-restart");
        assert!(work.read(|view, _| view.settings_dialog.is_none()));
        work.until("TypeScript did not restart from the README tab", |work| {
            work.read(|view, _| {
                view.language_server_ready()
                    && view
                        .language_server_process_id()
                        .is_some_and(|pid| pid != old)
            })
        });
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
    let path = work.write("memory.ts", "export const value = 1;\n");
    work.open(&path);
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

fn style_workbench(path: &std::path::Path, trusted: bool, cx: &mut TestAppContext) -> Workbench {
    cx.executor().allow_parking();
    let mut work = Workbench::new(path, cx);
    let support = tempfile::tempdir().unwrap();
    work.update(|view, _, cx| {
        view.lsp_shutdown_started = true;
        let mut settings = view.settings.clone();
        settings.prettier_enabled = false;
        settings.eslint_enabled = false;
        settings.project_errors = false;
        view.apply_settings(Ok(settings), cx);
        view.begin_folder_trust(support.path().to_owned(), cx);
    });
    work.until("folder trust prompt", |work| {
        work.read(|view, _| view.trust_dialog_visible())
    });
    work.update(|view, _, cx| view.answer_folder_trust(trusted, cx));
    work.until("folder trust answer", |work| {
        work.read(|view, _| view.server_trust() == Some(trusted))
    });
    work
}

fn open_code_style(work: &mut Workbench) {
    work.visual.dispatch_action(actions::CodeStyleSettings);
    work.settle();
    assert!(work.bounds("settings-code-style-page").is_some());
    assert!(work.read(|view, _| view.text_target().is_none()));
}

fn wait_for_indent(work: &mut Workbench, value: &str) {
    work.until(&format!("indent size {value} in Settings"), |work| {
        work.read(|view, _| {
            let page = view.code_style_page_data();
            !page.refreshing && page.rows[0].value == value
        })
    });
}

#[gpui::test]
fn the_code_style_page_lists_each_value_with_its_source(cx: &mut TestAppContext) {
    use crate::state::scenes::AnalysisScene;

    let root = tempfile::tempdir().unwrap();
    let mut work = style_workbench(root.path(), true, cx);
    std::fs::create_dir_all(work.root.join("src/analysis")).unwrap();
    let path = work.write("src/analysis/quiet.ts", "export const value = 1;\n");
    work.update(|view, _, _| view.freeze_code_style_for_driver());
    work.open(&path);
    work.until("style scene document ready", |work| {
        work.read(|view, _| view.documents_ready() && view.active_syntax_ready())
    });
    work.update(|view, window, cx| {
        view.arrange_analysis_scene(AnalysisScene::CodeStyle, window, cx);
    });
    work.settle();
    let page = work.read(|view, _| view.code_style_page_data());
    assert_eq!(page.header, "src/analysis/quiet.ts · formatted by Prettier");
    assert!(!page.unread && !page.refreshing);
    assert_eq!(
        page.rows
            .iter()
            .map(|row| (row.label, row.value.as_str(), row.source.as_str()))
            .collect::<Vec<_>>(),
        [
            ("Indent size", "4", ".editorconfig:3"),
            ("Indent style", "Spaces", "Prettier default"),
            ("Quotes", "Single", ".prettierrc"),
            ("Semicolons", "Insert", "Prettier default"),
            ("Trailing commas", "All", "Prettier default"),
            ("Spaces inside braces", "Yes", "Prettier default"),
            ("Spaces inside brackets", "No", "Prettier"),
            ("Import quote", "Same as quote style", ".prettierrc"),
            ("Type-only imports", "Yes", "eslint.config.js"),
            ("Import path style", "Relative", "Fogbow settings"),
        ],
    );
    assert!(page.rows.iter().all(|row| row.note.is_none()));
    for row in page.rows {
        assert!(work.bounds(row.label).is_some(), "missing {}", row.label);
    }
    assert!(work.bounds("code-style-precedence").is_some());
}

#[gpui::test]
fn sources_are_project_relative_through_a_symlinked_root(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let actual = directory.path().join("project");
    std::fs::create_dir_all(actual.join("packages/client")).unwrap();
    let linked = directory.path().join("linked");
    std::os::unix::fs::symlink(&actual, &linked).unwrap();
    let mut work = style_workbench(&linked, true, cx);
    work.write(
        "packages/client/.editorconfig",
        "[*]\nindent_style = space\nindent_size = 5\n",
    );
    let file = work.write("packages/client/index.ts", "export {};\n");
    work.open(&file);
    open_code_style(&mut work);
    wait_for_indent(&mut work, "5");
    let page = work.read(|view, _| view.code_style_page_data());
    assert_eq!(
        page.header,
        "packages/client/index.ts · formatted by TypeScript"
    );
    assert_eq!(page.rows[0].source, "packages/client/.editorconfig:3");
}

#[gpui::test]
fn no_active_file_shows_the_project_default(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = style_workbench(root.path(), true, cx);
    work.update(|view, _, cx| {
        let loaded = settings::load(&view.settings, Some(r#"{"codeStyle.quotes":"double"}"#));
        view.apply_settings(loaded, cx);
    });
    open_code_style(&mut work);
    let notes = work.write("notes.txt", "No code style scope\n");
    for path in [None, Some(notes)] {
        if let Some(path) = path {
            work.keys("escape");
            work.open(&path);
            open_code_style(&mut work);
        }
        let page = work.read(|view, _| view.code_style_page_data());
        assert_eq!(page.header, "Project default");
        assert!(!page.unread && !page.refreshing);
        assert_eq!(page.rows[2].value, "Double");
        assert_eq!(page.rows[2].source, "Fogbow settings");
        assert_eq!(page.rows[3].source, "default");
    }
}

#[gpui::test]
fn an_untrusted_folder_says_tools_are_not_read(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = style_workbench(root.path(), false, cx);
    work.write(
        ".editorconfig",
        "[*]\nindent_style = space\nindent_size = 6\n",
    );
    let path = work.write("file.ts", "export {};\n");
    work.open(&path);
    open_code_style(&mut work);
    work.until("EditorConfig source", |work| {
        work.read(|view, _| view.code_style_page_data().rows[0].source == ".editorconfig:3")
    });
    let page = work.read(|view, _| view.code_style_page_data());
    assert!(page.unread && !page.refreshing);
    assert_eq!(page.rows[0].value, "6");
    assert_eq!(page.rows[2].source, "default");
    assert!(work.bounds("code-style-unread").is_some());
}

#[gpui::test]
fn a_declared_missing_prettier_is_shown_as_selected_and_unavailable(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let mut work = style_workbench(directory.path(), true, cx);
    work.update(|view, _, cx| {
        let mut settings = view.settings.clone();
        settings.prettier_enabled = true;
        view.apply_settings(Ok(settings), cx);
    });
    work.write("package.json", r#"{"devDependencies":{"prettier":"3"}}"#);
    let path = work.write("a.ts", "const foo = 1;");
    work.open(&path);
    wait_for_indent(&mut work, "4");
    work.until(
        "Reformat is available through the declared formatter",
        |work| work.read(|view, _| view.action_context().can_reformat),
    );
    work.keys("alt-cmd-l");
    work.until("Reformat reports the missing Prettier", |work| {
        work.read(|view, _| {
            view.code_quality
                .notice
                .as_ref()
                .is_some_and(|notice| notice.0.contains("Project-local prettier was not found"))
        })
    });
    open_code_style(&mut work);
    let header = work.read(|view, _| view.code_style_page_data().header);
    assert_eq!(header, "a.ts · Prettier selected (unavailable)");
}

#[gpui::test]
fn the_page_follows_a_config_save_while_open(cx: &mut TestAppContext) {
    use gpui::EntityInputHandler;

    let root = tempfile::tempdir().unwrap();
    let mut work = style_workbench(root.path(), true, cx);
    let original = "[*]\nindent_style = space\nindent_size = 3\n";
    let updated = original.replace("= 3", "= 6");
    let config = work.write(".editorconfig", original);
    let config_id = work.open(&config);
    work.keys("cmd-a");
    work.update(|view, window, cx| view.replace_text_in_range(None, &updated, window, cx));
    assert_eq!(work.text(config_id), updated);
    let path = work.write("file.ts", "export {};\n");
    let file_id = work.open(&path);
    open_code_style(&mut work);
    wait_for_indent(&mut work, "3");
    work.update(|view, _, cx| view.save_document(config_id, cx));
    work.until("style config was written", |_| {
        std::fs::read_to_string(&config).unwrap() == updated
    });
    wait_for_indent(&mut work, "6");
    assert_eq!(std::fs::read_to_string(config).unwrap(), updated);
    work.read(|view, _| {
        assert_eq!(view.documents.active, Some(file_id));
        assert_eq!(view.settings_dialog.as_ref().unwrap().page, Page::CodeStyle);
        assert_eq!(
            view.code_style_page_data().rows[0].source,
            ".editorconfig:3"
        );
    });
}

#[gpui::test]
fn trailing_commas_are_marked_as_not_applied_by_typescript(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = style_workbench(root.path(), true, cx);
    work.update(|view, _, cx| {
        let loaded = settings::load(
            &view.settings,
            Some(r#"{"codeStyle.trailingCommas":"all"}"#),
        );
        view.apply_settings(loaded, cx);
    });
    let file = work.write("file.ts", "export {};\n");
    work.open(&file);
    open_code_style(&mut work);
    let page = work.read(|view, _| view.code_style_page_data());
    let row = &page.rows[4];
    assert_eq!(row.label, "Trailing commas");
    assert_eq!(row.value, "All");
    assert_eq!(row.source, "Fogbow settings");
    assert_eq!(row.note, Some("Not applied by the TypeScript formatter"));
    let label = work.bounds("Trailing commas").unwrap();
    let note = work
        .bounds("Not applied by the TypeScript formatter")
        .unwrap();
    let indent = work.read(|_, cx| cx.global::<ThemeAdapter>().scales.metric.tree_indent);
    assert_eq!(note.left(), label.left() + length(indent));
}

#[gpui::test]
fn the_page_keeps_the_previous_style_during_refresh(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = style_workbench(root.path(), true, cx);
    let config = "[*]\nindent_style = space\nindent_size = 5\n";
    work.write(".editorconfig", config);
    let file = work.write("file.ts", "export {};\n");
    work.open(&file);
    open_code_style(&mut work);
    wait_for_indent(&mut work, "5");
    work.write(".editorconfig", config.replace("= 5", "= 7"));
    work.update(|view, _, cx| {
        view.code_style_config_changed(crate::tree::StyleConfigChanged::ALL, cx);
        view.sync_code_style(cx);
        assert!(view.documents.active().unwrap().code_style.is_none());
        let page = view.code_style_page_data();
        assert!(page.refreshing);
        assert_eq!(page.rows[0].value, "5");
        assert_eq!(page.rows[0].source, ".editorconfig:3");
    });
    wait_for_indent(&mut work, "7");
}

#[gpui::test]
fn previous_style_is_scoped_to_the_file_root_and_trust(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = style_workbench(root.path(), true, cx);
    work.write(
        ".editorconfig",
        "[*]\nindent_style = space\nindent_size = 5\n",
    );
    std::fs::create_dir(work.root.join("packages")).unwrap();
    work.write("packages/.editorconfig", "[*]\nindent_size = 6\n");
    let first = work.write("first.ts", "export {};\n");
    let second = work.write("packages/second.ts", "export {};\n");
    let second_id = work.open(&second);
    wait_for_indent(&mut work, "6");
    let first_id = work.open(&first);
    open_code_style(&mut work);
    wait_for_indent(&mut work, "5");
    let other_root = tempfile::tempdir().unwrap();
    work.update(|view, _, cx| {
        view.code_style_config_changed(crate::tree::StyleConfigChanged::ALL, cx);
        view.sync_code_style(cx);
        assert_eq!(
            view.previous_code_style_for_page()
                .unwrap()
                .indent_size
                .value,
            5
        );
        view.documents.switch(second_id);
        assert_eq!(
            view.previous_code_style_for_page()
                .unwrap()
                .indent_size
                .value,
            6
        );
        view.documents.switch(first_id);
        let original = view
            .canonical_file_operation_root
            .replace(other_root.path().to_owned());
        assert!(view.previous_code_style_for_page().is_none());
        view.canonical_file_operation_root = original;
        let original_trust = view.folder_trust.take();
        assert!(view.previous_code_style_for_page().is_none());
        view.folder_trust = original_trust;
    });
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

#[gpui::test]
fn version_control_precedes_the_postfix_templates_group(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    open(&mut work);
    let editor = work.bounds("settings-code-style").unwrap();
    let typescript = work.bounds("settings-typescript-server").unwrap();
    let version_control = work.bounds("settings-version-control").unwrap();
    assert!(editor.bottom() <= typescript.top());
    assert!(typescript.bottom() <= version_control.top());
    let completion = work.bounds("settings-completion-group").unwrap();
    assert!(version_control.bottom() <= completion.top());
}

#[gpui::test]
fn settings_sidebar_ends_with_debugger_todo_and_code_vision(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    open(&mut work);
    let editor = work.bounds("settings-code-style").unwrap();
    let typescript = work.bounds("settings-typescript-server").unwrap();
    let web = work.bounds("settings-web-languages").unwrap();
    let version_control = work.bounds("settings-version-control").unwrap();
    let debugger = work.bounds("settings-debugger").unwrap();
    let todo = work.bounds("settings-todo").unwrap();
    let code_vision = work.bounds("settings-code-vision").unwrap();
    assert!(editor.bottom() <= typescript.top());
    assert_eq!(typescript.bottom(), web.top());
    assert!(web.bottom() <= version_control.top());
    let postfix = work.bounds("settings-postfix-templates").unwrap();
    assert!(version_control.bottom() <= postfix.top());
    assert_eq!(postfix.bottom(), debugger.top());
    assert_eq!(debugger.bottom(), todo.top());
    assert_eq!(todo.bottom(), code_vision.top());
    work.click("settings-todo");
    assert!(work.bounds("settings-todo-page").is_some());
}

fn open_todo_settings(work: &mut Workbench) {
    open(work);
    work.click("settings-todo");
}

#[gpui::test]
fn todo_patterns_add_toggle_and_remove_rescan_the_open_window(cx: &mut TestAppContext) {
    use crate::state::dock::ToolWindowId;
    use std::{fs, time::Duration};

    let root = tempfile::tempdir().unwrap();
    let directory = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("notes.ts"),
        "// TODO base\n// NOTE upper\n// note lower\n",
    )
    .unwrap();
    let mut work = Workbench::new(root.path(), cx);
    let path = configure_memory(&mut work, directory.path());
    work.update(|view, window, cx| view.show_tool_window(ToolWindowId::Todo, window, cx));

    fn assert_comments(work: &mut Workbench, expected: &[&str]) {
        work.until("TODO pattern rescan did not settle", |work| {
            work.read(|view, _| view.todo_window.settled())
        });
        work.read(|view, _| {
            let comments = view
                .todo_window
                .snapshot
                .values()
                .flatten()
                .map(|item| item.text.as_str())
                .collect::<Vec<_>>();
            assert_eq!(comments, expected);
        });
        assert!(work.bounds("todo-list").is_some());
    }

    assert_comments(&mut work, &["TODO base"]);
    open_todo_settings(&mut work);
    work.click("settings-todo-field");
    work.visual.simulate_input(r"\bNOTE\b");
    work.settle();
    work.click("settings-todo-add");
    assert!(work.bounds("settings-todo-case-0").is_some());
    let on_disk = || {
        crate::foundation::read_settings(directory.path())
            .unwrap()
            .todo_patterns
    };
    assert_eq!(
        on_disk(),
        [settings::TodoPattern {
            pattern: r"\bNOTE\b".into(),
            case_sensitive: false
        }]
    );
    work.visual
        .executor()
        .advance_clock(Duration::from_millis(300));
    assert_comments(&mut work, &["TODO base", "NOTE upper", "note lower"]);

    work.update(|view, _, cx| view.set_power_save(true, cx));
    work.click("settings-todo-case-0");
    assert!(on_disk()[0].case_sensitive);
    work.visual
        .executor()
        .advance_clock(Duration::from_millis(300));
    work.settle();
    work.read(|view, _| {
        assert!(view.todo_window.pending.rescan);
        assert!(view.todo_window.task.is_none());
        assert_eq!(view.todo_window.snapshot.values().flatten().count(), 3);
    });
    work.update(|view, _, cx| view.set_power_save(false, cx));
    assert_comments(&mut work, &["TODO base", "NOTE upper"]);

    work.click("settings-todo-remove-0");
    assert!(on_disk().is_empty());
    assert!(work.bounds("settings-todo-case-0").is_none());
    assert!(
        fs::read_to_string(path)
            .unwrap()
            .contains("// TypeScript heap limit")
    );
    work.visual
        .executor()
        .advance_clock(Duration::from_millis(300));
    assert_comments(&mut work, &["TODO base"]);
}

#[gpui::test]
fn invalid_todo_pattern_shows_an_error_and_writes_nothing(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let directory = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    let path = configure_memory(&mut work, directory.path());
    open_todo_settings(&mut work);
    work.visual.simulate_input("[");
    work.keys("enter");
    assert!(work.bounds("settings-todo-error").is_some());
    work.read(|view, _| {
        let dialog = view.settings_dialog.as_ref().unwrap();
        assert!(
            dialog
                .todo_error
                .as_ref()
                .unwrap()
                .contains("unclosed character class")
        );
        assert_eq!(dialog.todo_input.text(), "[");
        assert!(view.settings.todo_patterns.is_empty());
    });
    assert_eq!(std::fs::read_to_string(path).unwrap(), SOURCE);
}

#[gpui::test]
fn marked_text_renders_in_the_todo_pattern_field(cx: &mut TestAppContext) {
    use crate::theme_adapter::color;
    use gpui::EntityInputHandler;

    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    open_todo_settings(&mut work);
    work.mark("tiếng");
    let field = work.bounds("settings-todo-field").unwrap();
    work.read(|view, _| {
        let input = view.text_target().unwrap();
        assert_eq!(input.text(), "tiếng");
        assert_eq!(input.buffer.serialize(), "");
        assert!(field.contains(&view.input.line_bounds.unwrap().center()));
    });
    work.update(|view, window, cx| {
        assert_eq!(view.marked_text_range(window, cx), Some(0..5));
    });
    work.visual.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
        let theme = cx.global::<ThemeAdapter>();
        let scale = window.scale_factor();
        let ink = color(theme.theme.color.text_primary);
        let hairline = length(theme.scales.border.hairline);
        let hairline = gpui::Bounds::new(field.origin, size(hairline, hairline))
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

fn todo_pattern_composition_key(cx: &mut TestAppContext, key: &str, expected: &str) {
    let root = tempfile::tempdir().unwrap();
    let directory = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    let path = configure_memory(&mut work, directory.path());
    open_todo_settings(&mut work);
    work.mark("tiếng");
    work.click("settings-todo-add");
    assert!(work.read(|view, _| view.input_composition().is_some()));
    work.keys(key);
    work.read(|view, _| {
        assert_eq!(view.settings_dialog.as_ref().unwrap().page, Page::Todo);
        let input = view.text_target().unwrap();
        assert!(input.composition().is_none());
        assert_eq!(input.buffer.serialize(), expected);
    });
    assert_eq!(std::fs::read_to_string(path).unwrap(), SOURCE);
}

#[gpui::test]
fn todo_pattern_enter_commits_composition_without_adding(cx: &mut TestAppContext) {
    todo_pattern_composition_key(cx, "enter", "tiếng");
}

#[gpui::test]
fn todo_pattern_escape_clears_composition_without_closing(cx: &mut TestAppContext) {
    todo_pattern_composition_key(cx, "escape", "");
}

#[gpui::test]
fn todo_pattern_tab_consumes_composition_and_keeps_the_field(cx: &mut TestAppContext) {
    todo_pattern_composition_key(cx, "tab", "tiếng");
}

#[gpui::test]
fn the_inline_author_checkbox_writes_the_setting(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    let path = config.path().join("settings.json");
    let original = "// Keep this comment\n{\n  \"editor.tabSize\": 2,\n}\n";
    std::fs::write(&path, original).unwrap();
    let mut work = Workbench::new(root.path(), cx);
    work.update(|view, _, _| view.config_directory = Some(config.path().to_owned()));
    open(&mut work);
    work.click("settings-version-control");
    assert!(work.bounds("settings-version-control-page").is_some());
    assert!(!work.read(|view, _| view.settings.git_annotate_inline_author));
    for enabled in [true, false] {
        work.click("settings-inline-author");
        let saved = std::fs::read_to_string(&path).unwrap();
        let entry = format!("\n  \"git.annotate.inlineAuthor\": {enabled},");
        assert!(saved.contains(&entry));
        assert_eq!(saved.replacen(&entry, "", 1), original);
        assert_eq!(
            work.read(|view, _| view.settings.git_annotate_inline_author),
            enabled
        );
    }
}

#[gpui::test]
fn postfix_settings_append_their_group_and_persist_keyboard_toggles(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    let path = config.path().join("settings.json");
    std::fs::write(
        &path,
        "{\n  // keep\n  \"editor.postfix.disabled\": \"log\",\n}\n",
    )
    .unwrap();
    let mut work = Workbench::new(root.path(), cx);
    work.update(|view, _, cx| {
        view.config_directory = Some(config.path().to_owned());
        view.apply_settings(crate::foundation::read_settings(config.path()), cx);
    });
    open(&mut work);
    let languages = work.bounds("settings-languages-group").unwrap();
    let completion = work.bounds("settings-completion-group").unwrap();
    assert!(completion.origin.y >= languages.bottom());
    work.click("settings-postfix-templates");
    assert!(work.bounds("settings-postfix-page").is_some());
    assert!(work.bounds("settings-postfix-row-1").is_some());
    work.keys("down space");
    let stored = std::fs::read_to_string(&path).unwrap();
    assert!(stored.contains("// keep"));
    assert!(stored.contains("\"if;log\""));
    work.read(|view, _| {
        assert_eq!(view.settings.postfix_disabled, "if;log");
        assert_eq!(view.settings_dialog.as_ref().unwrap().postfix_selected, 1);
    });
    work.keys("up space");
    work.read(|view, _| assert!(!view.settings.postfix_enabled));
    let source = std::fs::read_to_string(&path).unwrap();
    let loaded = settings::load(&settings::Settings::default(), Some(&source)).unwrap();
    assert!(!loaded.postfix_enabled);
    assert_eq!(loaded.postfix_disabled, "if;log");
    work.keys("space escape");
    assert!(work.read(|view, _| view.settings.postfix_enabled));
}

#[gpui::test]
fn one_languages_header_controls_all_settings_rows(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    open(&mut work);
    let group = work.bounds("settings-languages-group").unwrap();
    let typescript = work.bounds("settings-typescript-server").unwrap();
    let web = work.bounds("settings-web-languages").unwrap();
    let python = work.bounds("settings-python").unwrap();
    let rust = work.bounds("settings-rust").unwrap();
    assert_eq!(group.bottom(), typescript.top());
    assert_eq!(typescript.bottom(), web.top());
    assert_eq!(web.bottom(), python.top());
    assert_eq!(python.bottom(), rust.top());
    let editor = work.bounds("settings-editor-group").unwrap();
    let code_style = work.bounds("settings-code-style").unwrap();
    assert_eq!(editor.bottom(), code_style.top());
    assert_eq!(code_style.bottom(), group.top());
    let version_control = work.bounds("settings-version-control").unwrap();
    assert_eq!(rust.bottom(), version_control.top());
    let completion = work.bounds("settings-completion-group").unwrap();
    assert_eq!(version_control.bottom(), completion.top());
    let postfix = work.bounds("settings-postfix-templates").unwrap();
    assert_eq!(completion.bottom(), postfix.top());
    work.click("settings-languages-group");
    assert!(work.bounds("settings-typescript-server").is_none());
    assert!(work.bounds("settings-web-languages").is_none());
    assert!(work.bounds("settings-python").is_none());
    assert!(work.bounds("settings-rust").is_none());
    assert!(work.bounds("settings-code-style").is_some());
    assert!(work.bounds("settings-version-control").is_some());
    work.click("settings-languages-group");
    assert!(work.bounds("settings-python").is_some());
    work.click("settings-web-languages");
    assert!(work.bounds("settings-web-languages-page").is_some());
    work.read(|view, _| {
        assert_eq!(
            view.settings_dialog.as_ref().unwrap().page,
            Page::WebLanguages
        );
        assert!(view.text_target().is_none());
    });
}

mod formatter_note_typography {
    use super::*;

    #[gpui::test]
    fn the_formatter_note_uses_the_extra_small_ui_type(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let mut work = style_workbench(root.path(), true, cx);
        work.update(|view, _, cx| {
            let loaded = settings::load(
                &view.settings,
                Some(r#"{"codeStyle.trailingCommas":"all"}"#),
            );
            view.apply_settings(loaded, cx);
        });
        let file = work.write("file.ts", "export {};\n");
        work.open(&file);
        open_code_style(&mut work);
        let label = work.bounds("Trailing commas").unwrap();
        let note = work
            .bounds("Not applied by the TypeScript formatter")
            .unwrap();
        let (xs, sm) = work.read(|_, cx| {
            let typography = &cx.global::<ThemeAdapter>().scales.typography;
            (typography.ui_xs.line, typography.ui_sm.line)
        });
        assert!(xs < sm);
        assert_eq!(note.size.height, length(xs));
        assert!(note.size.height < label.size.height);
    }
}

#[gpui::test]
fn settings_same_name_single_page_groups_are_selectable_leaves(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    open(&mut work);

    for (group, row, page) in [
        (
            "settings-version-control-group",
            "settings-version-control",
            Page::VersionControl,
        ),
        (
            "settings-debugger-group",
            "settings-debugger",
            Page::Debugger,
        ),
        ("settings-todo-group", "settings-todo", Page::Todo),
        (
            "settings-code-vision-group",
            "settings-code-vision",
            Page::CodeVision,
        ),
    ] {
        assert!(work.bounds(group).is_none(), "{group} duplicated its page");
        work.click(row);
        work.read(|view, _| assert_eq!(view.settings_dialog.as_ref().unwrap().page, page));
    }

    work.click("settings-languages-group");
    assert!(work.bounds("settings-typescript-server").is_none());
    assert!(work.bounds("settings-web-languages").is_none());
    work.click("settings-languages-group");
    assert!(work.bounds("settings-typescript-server").is_some());
    assert!(work.bounds("settings-web-languages").is_some());
}

#[gpui::test]
fn the_python_action_opens_the_page_under_languages(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    work.visual
        .simulate_resize(size(length(1440.), length(900.)));
    work.visual.dispatch_action(actions::PythonSettings);
    work.settle();

    let web = work.bounds("settings-web-languages").unwrap();
    let python = work.bounds("settings-python").unwrap();
    assert!(web.bottom() <= python.top());
    work.click("settings-languages-group");
    assert!(work.bounds("settings-python").is_none());
    work.click("settings-languages-group");
    assert!(work.bounds("settings-python").is_some());
    assert!(work.bounds("settings-python-page").is_some());
    work.read(|view, _| assert_eq!(view.settings_dialog.as_ref().unwrap().page, Page::Python));
}

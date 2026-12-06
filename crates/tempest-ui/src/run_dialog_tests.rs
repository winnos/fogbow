use std::{fs, path::PathBuf};

use gpui::{
    App, Context, Entity, EntityInputHandler, Modifiers, MouseButton, TestAppContext,
    VisualTestContext, Window,
};
use tempest_run::{
    Browser, BrowserDebug, CONFIG_PATH, DebugRequest, RunConfiguration, Target, load_configurations,
};

use crate::{
    actions,
    foundation::Foundation,
    project_switch,
    state::{
        actions::ActionId,
        run_configs::Invalid,
        run_dialog::{Choice, Field, Focus, Kind},
        scenes::Step,
        theme::Appearance,
    },
    theme_adapter::{ThemeAdapter, register_fonts},
};

struct Workbench {
    _temp: tempfile::TempDir,
    root: PathBuf,
    other: PathBuf,
    support: PathBuf,
    owner: Entity<Foundation>,
    visual: VisualTestContext,
}

impl Workbench {
    fn new(cx: &mut TestAppContext, initial_file: Option<&str>, appearance: Appearance) -> Self {
        cx.executor().allow_parking();
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().canonicalize().unwrap();
        let root = path.join("project");
        let other = path.join("another");
        let support = path.join("support");
        fs::create_dir_all(root.join(".tempest")).unwrap();
        fs::create_dir(&other).unwrap();
        fs::write(
            root.join("package.json"),
            r#"{"name":"example","scripts":{"dev":"vite","build":"vite build"}}"#,
        )
        .unwrap();
        if let Some(contents) = initial_file {
            fs::write(root.join(CONFIG_PATH), contents).unwrap();
        }
        cx.update(|app| {
            gpui_component::init(app);
            register_fonts(app);
            app.set_global(ThemeAdapter::new(appearance));
            app.bind_keys(actions::key_bindings(app));
            project_switch::install(support.clone(), &root, |_| {}, app);
        });
        let window = cx.add_window(|window, cx| {
            let mut view = Foundation::new(window, cx);
            view.open_project(root.clone(), cx);
            view
        });
        let owner = window.root(cx).unwrap();
        let visual = VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        Self {
            _temp: temp,
            root,
            other,
            support,
            owner,
            visual,
        }
    }

    fn existing_command(cx: &mut TestAppContext) -> Self {
        let mut app = Self::new(
            cx,
            Some(
                r#"{"configurations":[{"name":"Type check","type":"command","command":"npm run check","cwd":"."}]}"#,
            ),
            Appearance::Dark,
        );
        app.open();
        app
    }

    fn existing_browser(cx: &mut TestAppContext) -> Self {
        let mut app = Self::new(
            cx,
            Some(
                r#"{"configurations":[{"name":"Web","type":"javascript-debug","browser":"chrome","request":"attach","url":"http://localhost:5173","port":9222}]}"#,
            ),
            Appearance::Dark,
        );
        app.open();
        app
    }

    fn open(&mut self) {
        self.visual.dispatch_action(actions::EditConfigurations);
        self.visual.run_until_parked();
        assert!(self.visual.debug_bounds("run-dialog").is_some());
    }

    fn update(&mut self, f: impl FnOnce(&mut Foundation, &mut Window, &mut Context<Foundation>)) {
        self.visual
            .update(|window, cx| self.owner.update(cx, |view, cx| f(view, window, cx)));
        self.visual.run_until_parked();
    }

    fn read<T>(&self, f: impl FnOnce(&Foundation, &App) -> T) -> T {
        self.owner.read_with(&self.visual, f)
    }

    fn click(&mut self, id: &'static str) {
        let point = self
            .visual
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("missing {id}"))
            .center();
        self.visual
            .simulate_mouse_down(point, MouseButton::Left, Modifiers::default());
        self.visual
            .simulate_mouse_up(point, MouseButton::Left, Modifiers::default());
        self.visual.run_until_parked();
    }

    fn field(&mut self, field: Field) {
        self.click(match field {
            Field::Name => "run-dialog-name",
            Field::Command => "run-dialog-command",
            Field::WorkingDirectory => "run-dialog-directory",
            Field::Url => "run-dialog-url",
            Field::Port => "run-dialog-port",
            Field::PythonEntry => "run-dialog-python-entry",
            Field::PythonArguments => "run-dialog-python-arguments",
        });
        assert_eq!(
            self.read(|view, _| view.run_dialog.as_ref().unwrap().model.focus),
            Focus::Text(field)
        );
    }

    fn mark(&mut self, text: &str) {
        self.visual.simulate_keystrokes("cmd-a");
        self.update(|view, window, cx| {
            view.replace_and_mark_text_in_range(None, text, None, window, cx)
        });
        self.read(|view, _| {
            let line = view.line_input.as_ref().unwrap();
            assert_eq!(line.composition().unwrap().text, text);
            assert_eq!(line.text(), text);
            assert_ne!(line.buffer.serialize(), text);
            assert!(view.input.line_bounds.is_some());
        });
    }

    fn committed(&self, field: Field, text: &str) {
        self.read(|view, _| {
            let form = view.run_dialog.as_ref().unwrap();
            assert_eq!(form.model.current().unwrap().text(field), text);
            assert!(
                view.line_input
                    .as_ref()
                    .is_none_or(|line| line.composition().is_none())
            );
        });
    }
}

#[gpui::test]
fn the_command_palette_opens_the_run_dialog(cx: &mut TestAppContext) {
    let mut app = Workbench::new(cx, None, Appearance::Dark);
    app.visual.dispatch_action(actions::CommandPalette);
    app.visual.run_until_parked();
    app.visual.simulate_input("Edit Configurations");
    app.read(|view, _| {
        let popup = view.popup.as_ref().unwrap();
        let index = popup.state.filtered[popup.state.selected.unwrap()].index;
        assert_eq!(popup.actions[index], ActionId::EditConfigurations);
    });
    app.visual.simulate_keystrokes("enter");
    app.visual.update(|window, cx| {
        assert!(window.simulate_next_frame(cx) > 0);
    });
    app.visual.run_until_parked();
    assert!(app.visual.debug_bounds("run-dialog").is_some());
}

#[gpui::test]
fn ok_writes_the_configuration_file(cx: &mut TestAppContext) {
    let mut app = Workbench::new(cx, None, Appearance::Dark);
    app.open();
    app.click("run-dialog-add");
    app.visual.simulate_keystrokes("cmd-a");
    app.visual.simulate_input("chạy thử");
    app.click("run-dialog-ok");
    assert_eq!(
        load_configurations(&app.root).unwrap(),
        [RunConfiguration {
            name: "chạy thử".into(),
            target: Target::Script {
                package_dir: app.root.clone(),
                script: "dev".into()
            },
        }]
    );
    assert!(app.read(|view, _| view.run_dialog.is_none()));
}

#[gpui::test]
fn cancel_leaves_the_file_untouched(cx: &mut TestAppContext) {
    let mut app = Workbench::existing_command(cx);
    let path = app.root.join(CONFIG_PATH);
    let before = fs::read(&path).unwrap();
    app.click("run-dialog-remove");
    app.click("run-dialog-cancel");
    assert!(app.read(|view, _| view.run_dialog.is_none()));
    assert_eq!(fs::read(path).unwrap(), before);
}

#[gpui::test]
fn a_load_error_blocks_apply_and_ok_until_the_file_is_repaired(cx: &mut TestAppContext) {
    let malformed = "{\n  configurations: [";
    let mut app = Workbench::new(cx, Some(malformed), Appearance::Dark);
    app.open();
    assert!(app.visual.debug_bounds("run-dialog-file-error").is_some());
    assert_eq!(
        fs::read_to_string(app.root.join(CONFIG_PATH)).unwrap(),
        malformed
    );
    app.click("run-dialog-cancel");
    assert_eq!(
        fs::read_to_string(app.root.join(CONFIG_PATH)).unwrap(),
        malformed
    );
    app.open();
    app.click("run-dialog-add");
    app.click("run-dialog-apply");
    assert_eq!(
        fs::read_to_string(app.root.join(CONFIG_PATH)).unwrap(),
        malformed,
        "Apply overwrote a malformed file"
    );
    app.click("run-dialog-ok");
    assert_eq!(
        fs::read_to_string(app.root.join(CONFIG_PATH)).unwrap(),
        malformed,
        "OK overwrote a malformed file"
    );
    app.click("run-dialog-cancel");
    fs::write(app.root.join(CONFIG_PATH), r#"{"configurations":[]}"#).unwrap();
    app.open();
    assert!(app.visual.debug_bounds("run-dialog-file-error").is_none());
    app.click("run-dialog-add");
    app.click("run-dialog-ok");
    assert_eq!(load_configurations(&app.root).unwrap().len(), 1);
}

#[gpui::test]
fn an_externally_edited_configuration_file_is_preserved(cx: &mut TestAppContext) {
    let mut app = Workbench::existing_command(cx);
    let path = app.root.join(CONFIG_PATH);
    let external = "// even a comment is an edit\n{\"configurations\":[]}";
    fs::write(&path, external).unwrap();
    app.field(Field::Name);
    app.visual.simulate_keystrokes("cmd-a");
    app.visual.simulate_input("New draft name");
    for button in ["run-dialog-apply", "run-dialog-ok"] {
        app.click(button);
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            external,
            "{button} overwrote external edits"
        );
        assert!(app.visual.debug_bounds("run-dialog-file-error").is_some());
    }
    app.click("run-dialog-cancel");
    app.open();
    assert!(app.read(|view, _| view.run_dialog.as_ref().unwrap().model.entries.is_empty()));
}

#[gpui::test]
fn opening_the_run_dialog_refreshes_package_scripts(cx: &mut TestAppContext) {
    let mut app = Workbench::new(cx, None, Appearance::Dark);
    fs::write(
        app.root.join("package.json"),
        r#"{"name":"example","scripts":{"lint":"eslint . "}}"#,
    )
    .unwrap();
    app.open();
    app.click("run-dialog-add");
    app.click("run-dialog-ok");
    let saved = load_configurations(&app.root).unwrap();
    assert_eq!(
        saved[0].target,
        Target::Script {
            package_dir: app.root.join("."),
            script: "lint".into()
        },
        "dialog saved a script from the project-open package snapshot"
    );
}

#[gpui::test]
fn an_invalid_multiline_command_can_be_edited_without_rewriting_its_file(cx: &mut TestAppContext) {
    let file = r#"{"configurations":[{"name":"Broken","type":"command","command":"npm\nrun check","cwd":"."}]}"#;
    let mut app = Workbench::new(cx, Some(file), Appearance::Dark);
    app.open();
    app.field(Field::Command);
    assert!(app.visual.debug_bounds("run-dialog-invalid").is_some());
    app.click("run-dialog-ok");
    assert_eq!(
        fs::read_to_string(app.root.join(CONFIG_PATH)).unwrap(),
        file
    );
    app.visual.simulate_keystrokes("cmd-a");
    app.visual.simulate_input("npm run check");
    app.click("run-dialog-apply");
    assert!(app.read(|view, _| view.run_dialog.is_some()));
    assert_eq!(
        load_configurations(&app.root).unwrap()[0].target,
        Target::Command {
            line: "npm run check".into(),
            cwd: app.root.clone(),
        }
    );
}

#[gpui::test]
fn marked_text_in_the_name_field_is_previewed_and_enter_commits_only_the_mark(
    cx: &mut TestAppContext,
) {
    let mut app = Workbench::existing_command(cx);
    mark_then_enter(&mut app, Field::Name, "chạy thử");
}

#[gpui::test]
fn run_dialog_look_apply_saves_a_pending_name(cx: &mut TestAppContext) {
    for appearance in [Appearance::Dark, Appearance::Light] {
        let mut app = Workbench::new(
            cx,
            Some(
                r#"{"configurations":[{"name":"dev","type":"script","package":".","script":"dev"}]}"#,
            ),
            appearance,
        );
        app.open();
        app.mark("chạy thử");
        let apply = app.visual.debug_bounds("run-dialog-apply").unwrap();
        let bordered = app.visual.update(|window, cx| {
            let a = cx.global::<ThemeAdapter>();
            let scale = window.scale_factor();
            window.painted_quads().iter().any(|quad| {
                quad.bounds == apply.scale(scale)
                    && quad.border_color == crate::theme_adapter::color(a.theme.color.border_strong)
                    && quad.border_widths.top
                        == crate::theme_adapter::length(a.scales.border.hairline).scale(scale)
            })
        });
        app.click("run-dialog-apply");
        assert_eq!(load_configurations(&app.root).unwrap()[0].name, "chạy thử");
        app.committed(Field::Name, "chạy thử");
        assert!(bordered, "the enabled Apply paints the strong outline");

        app.visual.simulate_keystrokes("cmd-a");
        app.visual.simulate_input("another name");
        app.mark("chạy thử");
        app.click("run-dialog-apply");
        app.read(|view, _| {
            assert!(view.line_input.as_ref().unwrap().composition().is_some());
        });
    }
}

#[gpui::test]
fn run_dialog_look_places_list_controls_and_choice_chevrons(cx: &mut TestAppContext) {
    let mut app = Workbench::new(cx, None, Appearance::Dark);
    app.open();
    let add = app.visual.debug_bounds("run-dialog-add-icon").unwrap();
    let remove = app.visual.debug_bounds("run-dialog-remove-icon").unwrap();
    assert!(add.right() <= remove.left());
    assert_eq!(add.center().y, remove.center().y);
    app.click("run-dialog-add");
    assert_eq!(
        app.read(|view, _| view.run_dialog.as_ref().unwrap().model.entries.len()),
        1
    );
    for (field, arrow) in [
        ("run-dialog-choice-0", "run-dialog-choice-chevron-0"),
        ("run-dialog-choice-1", "run-dialog-choice-chevron-1"),
        ("run-dialog-choice-2", "run-dialog-choice-chevron-2"),
    ] {
        let bounds = app.visual.debug_bounds(field).unwrap();
        let chevron = app.visual.debug_bounds(arrow).unwrap();
        assert!(chevron.left() > bounds.center().x && chevron.right() <= bounds.right());
        assert_eq!(chevron.center().y, bounds.center().y);
    }
    app.click("run-dialog-remove");
    assert!(app.read(|view, _| view.run_dialog.as_ref().unwrap().model.entries.is_empty()));
}

#[gpui::test]
fn marked_text_in_the_command_field_is_previewed_and_enter_commits_only_the_mark(
    cx: &mut TestAppContext,
) {
    let mut app = Workbench::existing_command(cx);
    mark_then_enter(&mut app, Field::Command, "echo tiếng");
}

#[gpui::test]
fn marked_text_in_the_working_directory_field_is_previewed_and_enter_commits_only_the_mark(
    cx: &mut TestAppContext,
) {
    let mut app = Workbench::existing_command(cx);
    mark_then_enter(&mut app, Field::WorkingDirectory, "thư mục");
}

fn mark_then_enter(app: &mut Workbench, field: Field, text: &str) {
    app.field(field);
    let before = fs::read(app.root.join(CONFIG_PATH)).unwrap();
    app.mark(text);
    app.visual.simulate_keystrokes("enter");
    app.committed(field, text);
    assert_eq!(fs::read(app.root.join(CONFIG_PATH)).unwrap(), before);
}

#[gpui::test]
fn marked_text_in_the_command_field_survives_a_tab_to_the_next_field(cx: &mut TestAppContext) {
    let mut app = Workbench::existing_command(cx);
    app.field(Field::Command);
    app.mark("echo tiếng");
    app.visual.simulate_keystrokes("tab");
    app.committed(Field::Command, "echo tiếng");
    assert_eq!(
        app.read(|view, _| view.run_dialog.as_ref().unwrap().model.focus),
        Focus::Text(Field::WorkingDirectory)
    );
    app.mark("thư mục");
    app.visual.simulate_keystrokes("shift-tab");
    app.committed(Field::WorkingDirectory, "thư mục");
}

#[gpui::test]
fn marked_text_in_the_working_directory_field_is_committed_by_clicking_another_field(
    cx: &mut TestAppContext,
) {
    let mut app = Workbench::existing_command(cx);
    app.field(Field::WorkingDirectory);
    app.mark("thư mục");
    app.field(Field::Name);
    app.committed(Field::WorkingDirectory, "thư mục");
}

#[gpui::test]
fn escape_with_a_mark_clears_the_mark_before_closing(cx: &mut TestAppContext) {
    let mut app = Workbench::existing_command(cx);
    app.mark("chạy thử");
    app.visual.simulate_keystrokes("escape");
    app.committed(Field::Name, "Type check");
    app.visual.simulate_keystrokes("escape");
    assert!(app.read(|view, _| view.run_dialog.is_none()));
}

#[gpui::test]
fn the_type_menu_offers_javascript_debug(cx: &mut TestAppContext) {
    let mut app = Workbench::existing_command(cx);
    app.click("run-dialog-choice-0");
    app.read(|view, _| {
        let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
        assert_eq!(
            rows.iter().map(|row| row.title()).collect::<Vec<_>>(),
            ["Script", "Command", "JavaScript Debug", "Python"]
        );
    });
    app.click("menu-row-title-0-2");
    assert_eq!(
        app.read(|view, _| view
            .run_dialog
            .as_ref()
            .unwrap()
            .model
            .current()
            .unwrap()
            .kind()),
        Kind::JavaScriptDebug
    );
}

#[gpui::test]
fn ok_writes_a_javascript_debug_configuration(cx: &mut TestAppContext) {
    let mut app = Workbench::existing_command(cx);
    app.click("run-dialog-add");
    app.click("run-dialog-choice-0");
    app.click("menu-row-title-0-2");
    app.field(Field::Url);
    app.visual.simulate_input("http://localhost:5173/đường");
    app.click("run-dialog-browser");
    app.click("menu-row-title-0-1");
    app.click("run-dialog-request");
    app.click("menu-row-title-0-1");
    app.field(Field::Port);
    app.visual.simulate_keystrokes("cmd-a");
    app.visual.simulate_input("9333");
    app.click("run-dialog-before-launch");
    app.click("menu-row-title-0-1");
    app.click("run-dialog-ok");
    let saved = load_configurations(&app.root).unwrap();
    assert_eq!(
        saved[1].target,
        Target::JavaScriptDebug(Box::new(BrowserDebug {
            browser: Browser::Edge,
            request: DebugRequest::Attach { port: 9333 },
            url: Some("http://localhost:5173/đường".into()),
            web_root: app.root.clone(),
            before_launch: Some("Type check".into()),
        }))
    );
}

#[gpui::test]
fn marked_text_in_the_url_field_is_previewed_and_enter_commits_only_the_mark(
    cx: &mut TestAppContext,
) {
    let mut app = Workbench::existing_browser(cx);
    mark_then_enter(&mut app, Field::Url, "http://localhost:5173/tiếng");
}

#[gpui::test]
fn marked_text_in_the_port_field_is_previewed_and_enter_commits_only_the_mark(
    cx: &mut TestAppContext,
) {
    let mut app = Workbench::existing_browser(cx);
    mark_then_enter(&mut app, Field::Port, "chín");
}

fn browser_field_tab(cx: &mut TestAppContext, field: Field, mark: &str, next: Choice) {
    let mut app = Workbench::existing_browser(cx);
    app.field(field);
    app.mark(mark);
    app.visual.simulate_keystrokes("tab");
    app.committed(field, mark);
    assert_eq!(
        app.read(|view, _| view.run_dialog.as_ref().unwrap().model.focus),
        Focus::Choice(next)
    );
}

#[gpui::test]
fn marked_text_in_the_url_field_survives_a_tab_to_the_next_field(cx: &mut TestAppContext) {
    browser_field_tab(
        cx,
        Field::Url,
        "http://localhost:5173/tiếng",
        Choice::Browser,
    );
}

#[gpui::test]
fn marked_text_in_the_port_field_survives_a_tab_to_the_next_field(cx: &mut TestAppContext) {
    browser_field_tab(cx, Field::Port, "chín", Choice::BeforeLaunch);
}

fn browser_field_escape(cx: &mut TestAppContext, field: Field, mark: &str, original: &str) {
    let mut app = Workbench::existing_browser(cx);
    app.field(field);
    app.mark(mark);
    app.visual.simulate_keystrokes("escape");
    app.committed(field, original);
    app.visual.simulate_keystrokes("escape");
    assert!(app.read(|view, _| view.run_dialog.is_none()));
}

#[gpui::test]
fn escape_with_a_mark_in_the_url_field_clears_the_mark_before_closing(cx: &mut TestAppContext) {
    browser_field_escape(
        cx,
        Field::Url,
        "http://localhost:5173/tiếng",
        "http://localhost:5173",
    );
}

#[gpui::test]
fn escape_with_a_mark_in_the_port_field_clears_the_mark_before_closing(cx: &mut TestAppContext) {
    browser_field_escape(cx, Field::Port, "chín", "9222");
}

#[gpui::test]
fn a_marked_port_is_not_validated_until_committed(cx: &mut TestAppContext) {
    let mut app = Workbench::existing_browser(cx);
    let validity = |view: &Foundation, _: &App| {
        view.run_dialog
            .as_ref()
            .unwrap()
            .model
            .validate(
                &view.run_config_packages,
                view.canonical_file_operation_root.as_deref().unwrap(),
            )
            .remove(0)
    };
    app.field(Field::Port);
    app.mark("chín");
    assert!(app.read(validity).is_ok());
    app.visual.simulate_keystrokes("enter");
    assert_eq!(app.read(validity), Err(Invalid::Port));
}

#[gpui::test]
fn actions_are_disabled_while_the_dialog_is_open(cx: &mut TestAppContext) {
    let mut app = Workbench::existing_command(cx);
    let other = app.other.clone();
    app.update(|view, window, cx| {
        assert!(view.action_context().dialog_open);
        for id in [
            ActionId::EditConfigurations,
            ActionId::Terminal,
            ActionId::OpenFolder,
            ActionId::Quit,
        ] {
            assert!(!id.spec().enabled(&view.action_context(), true));
        }
        view.request_quit(cx);
        view.request_project_switch(other, window, cx);
        assert!(!view.quit_started);
        assert!(view.pending_project.is_none());
        assert!(!view.project_switch_waiting);
    });
}

#[gpui::test]
fn the_trust_dialog_stays_above_the_run_dialog(cx: &mut TestAppContext) {
    let mut app = Workbench::existing_command(cx);
    app.mark("chạy thử");
    let support = app.support.clone();
    app.update(|view, _, cx| view.begin_folder_trust(support, cx));
    assert!(app.visual.debug_bounds("modal-panel").is_some());
    app.read(|view, _| assert!(view.trust_dialog_visible()));
    app.committed(Field::Name, "chạy thử");
    app.visual.simulate_keystrokes("escape");
    assert!(app.read(|view, _| view.run_dialog.is_some()));
}

#[gpui::test]
fn the_script_choice_menu_updates_the_form(cx: &mut TestAppContext) {
    let mut app = Workbench::new(cx, None, Appearance::Dark);
    app.open();
    app.click("run-dialog-add");
    app.visual.simulate_keystrokes("tab tab tab enter");
    assert!(app.visual.debug_bounds("menu-row-title-0-1").is_some());
    app.visual.simulate_keystrokes("down down enter");
    app.click("run-dialog-ok");
    assert_eq!(
        load_configurations(&app.root).unwrap()[0].target,
        Target::Script {
            package_dir: app.root.clone(),
            script: "build".into(),
        }
    );
}

#[gpui::test]
fn the_dialog_scenes_render_in_both_themes_and_arrange_once(cx: &mut TestAppContext) {
    for appearance in [Appearance::Dark, Appearance::Light] {
        let mut app = Workbench::new(cx, None, appearance);
        for step in [
            Step::RunDialogScript,
            Step::RunDialogCommandInvalid,
            Step::RunDialogTelex,
        ] {
            app.update(|view, window, cx| {
                assert!(!view.arrange_run_dialog_scene(step, window, cx))
            });
            assert!(app.visual.debug_bounds("run-dialog").is_some());
            app.update(|view, window, cx| assert!(view.arrange_run_dialog_scene(step, window, cx)));
            assert_eq!(
                app.visual.debug_bounds("run-dialog-invalid").is_some(),
                step == Step::RunDialogCommandInvalid
            );
            app.read(|view, _| {
                let line = view.line_input.as_ref().unwrap();
                assert_eq!(
                    line.composition().map(|mark| mark.text.as_str()),
                    (step == Step::RunDialogTelex).then_some("chạy thử")
                );
            });
            app.click("run-dialog-cancel");
        }
        assert!(!app.root.join(CONFIG_PATH).exists());
    }
}

#[gpui::test]
fn package_choices_name_the_manager_and_show_the_script_preview(cx: &mut TestAppContext) {
    let mut app = Workbench::new(cx, None, Appearance::Dark);
    fs::write(
        app.root.join("package.json"),
        r#"{"name":"example","packageManager":"yarn@4.1.0","scripts":{"build site":"vite build"}}"#,
    )
    .unwrap();
    app.open();
    assert!(
        app.visual
            .debug_bounds("run-dialog-command-preview")
            .is_none()
    );
    app.click("run-dialog-add");
    app.click("run-dialog-choice-1");
    app.read(|view, _| {
        let menu = view.menu.as_ref().unwrap();
        assert_eq!(menu.state.levels[0].rows[0].title(), "example · Yarn Berry");
    });
    assert!(
        app.visual
            .debug_bounds("run-dialog-command-preview")
            .is_some()
    );

    let detected = tempest_run::detect(&app.root, &app.root);
    let preview = crate::run_dialog::command_preview(Some(detected), Some("build site")).unwrap();
    let (program, args) = tempest_run::command_line(detected.manager, "build site").unwrap();
    assert_eq!(
        shlex::split(&preview).unwrap(),
        std::iter::once(program.to_owned())
            .chain(args.into_iter().map(|arg| arg.into_string().unwrap()))
            .collect::<Vec<_>>()
    );
    assert!(crate::run_dialog::command_preview(Some(detected), None).is_none());
}

#[gpui::test]
fn package_labels_stay_relative_under_a_symlinked_root(cx: &mut TestAppContext) {
    let mut app = Workbench::new(cx, None, Appearance::Dark);
    let alias = app.root.with_file_name("alias");
    let member = app.root.join("packages/site");
    fs::create_dir_all(&member).unwrap();
    fs::write(
        app.root.join("package.json"),
        r#"{"workspaces":["packages/*"]}"#,
    )
    .unwrap();
    fs::write(
        member.join("package.json"),
        r#"{"packageManager":"pnpm@10.0.0","scripts":{"build":"vite build"}}"#,
    )
    .unwrap();
    std::os::unix::fs::symlink(&app.root, &alias).unwrap();
    app.update(|view, _, cx| view.open_project(alias, cx));
    app.open();
    app.click("run-dialog-add");
    app.click("run-dialog-choice-1");
    app.read(|view, _| {
        let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
        assert!(rows.iter().any(|row| row.title() == "packages/site · pnpm"));
    });
    app.visual.simulate_keystrokes("down down enter");
    app.visual.run_until_parked();
    assert!(
        app.visual
            .debug_bounds("run-dialog-command-preview")
            .is_some()
    );
}

#[gpui::test]
fn the_script_field_and_choices_name_the_manager_before_selection(cx: &mut TestAppContext) {
    use crate::state::run_dialog::Dialog;

    let mut app = Workbench::new(cx, None, Appearance::Dark);
    fs::write(
        app.root.join("package.json"),
        r#"{"name":"example","packageManager":"yarn@4.1.0","scripts":{"dev":"vite","build":"vite build"}}"#,
    )
    .unwrap();
    app.open();
    app.click("run-dialog-add");
    let root = app.root.clone();
    app.update(|view, _, cx| {
        view.run_dialog.as_mut().unwrap().model = Dialog::new(
            &[RunConfiguration {
                name: "Pick a script".into(),
                target: Target::Script {
                    package_dir: root.clone(),
                    script: String::new(),
                },
            }],
            Some(0),
            &root,
        );
        cx.notify();
    });
    assert!(
        app.visual
            .debug_bounds("run-dialog-command-preview")
            .is_none()
    );
    app.click("run-dialog-choice-2");
    app.read(|view, _| {
        let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
        assert_eq!(rows[0].title(), "dev · Yarn Berry");
        assert_eq!(rows[1].title(), "build · Yarn Berry");
    });
    assert!(
        app.visual
            .debug_bounds("run-dialog-script-manager")
            .is_some()
    );
    app.visual.simulate_keystrokes("down enter");
    app.read(|view, _| {
        assert_eq!(
            view.run_dialog
                .as_ref()
                .unwrap()
                .model
                .current()
                .unwrap()
                .script(),
            Some("dev")
        );
    });
}

#[gpui::test]
fn run_dialog_scene_detects_the_workspace_manager_for_a_member(cx: &mut TestAppContext) {
    let mut app = Workbench::new(cx, None, Appearance::Dark);
    let member = app.root.join("packages/site");
    fs::create_dir_all(&member).unwrap();
    fs::write(
        app.root.join("package.json"),
        r#"{"workspaces":["packages/*"]}"#,
    )
    .unwrap();
    fs::write(app.root.join("pnpm-lock.yaml"), "").unwrap();
    fs::write(
        member.join("package.json"),
        r#"{"name":"site","scripts":{"dev":"vite"}}"#,
    )
    .unwrap();
    let root = app.root.clone();
    app.update(|view, _, cx| view.open_project(root, cx));
    app.update(|view, window, cx| {
        assert!(!view.arrange_run_dialog_scene(Step::RunDialogScript, window, cx));
    });
    app.click("run-dialog-choice-1");
    app.read(|view, _| {
        let menu = view.menu.as_ref().unwrap();
        assert_eq!(menu.state.levels[0].rows[0].title(), "site · pnpm");
    });
}

#[test]
fn the_browser_attach_port_placeholder_uses_the_adapter_default() {
    let dialog = include_str!("run_dialog.rs");
    let placeholder = dialog.split_once("Field::Port,\n").unwrap().1;
    let placeholder = placeholder.lines().nth(1).unwrap().trim();
    assert_eq!(placeholder, "&BROWSER_ATTACH_PORT_PLACEHOLDER,");
    assert!(dialog.contains("|| tempest_dap::DEFAULT_BROWSER_ATTACH_PORT.to_string()"));
}

fn existing_python(cx: &mut TestAppContext) -> Workbench {
    let mut app = Workbench::new(
        cx,
        Some(
            r#"{"configurations":[{"name":"App","type":"python","module":"pkg.app","args":["--label","two words",""],"cwd":"src","launcher":"uv"}]}"#,
        ),
        Appearance::Dark,
    );
    fs::create_dir(app.root.join("src")).unwrap();
    app.open();
    app
}

#[gpui::test]
fn the_python_kind_is_offered_and_saves_a_python_entry(cx: &mut TestAppContext) {
    use tempest_run::{PythonEntry, PythonLauncher, PythonRun};
    let mut app = Workbench::existing_command(cx);
    app.click("run-dialog-add");
    app.click("run-dialog-choice-0");
    app.click("menu-row-title-0-3");
    app.click("run-dialog-python-entry-kind");
    app.click("menu-row-title-0-1");
    app.field(Field::PythonEntry);
    app.visual.simulate_input("pkg.app");
    app.field(Field::PythonArguments);
    app.visual
        .simulate_input(r#"--label "tiếng Việt" '' '$(no-command)'"#);
    app.click("run-dialog-python-launcher");
    app.click("menu-row-title-0-1");
    app.click("run-dialog-ok");
    let saved = load_configurations(&app.root).unwrap();
    assert_eq!(
        saved[0].target,
        Target::Command {
            line: "npm run check".into(),
            cwd: app.root.clone()
        }
    );
    assert_eq!(
        saved[1].target,
        Target::Python(Box::new(PythonRun {
            entry: PythonEntry::Module("pkg.app".into()),
            args: ["--label", "tiếng Việt", "", "$(no-command)"]
                .map(str::to_owned)
                .into(),
            cwd: app.root.clone(),
            launcher: PythonLauncher::Uv,
            interpreter: None,
        })),
    );
}

#[gpui::test]
fn a_python_script_saved_in_the_dialog_runs_with_its_arguments(cx: &mut TestAppContext) {
    use crate::{python_test_support::python_environment, state::trust::FolderTrust};

    let mut app = Workbench::new(cx, None, Appearance::Dark);
    let script = app.root.join("main.py");
    fs::write(&script, "print('hello')\n").unwrap();
    let bin = python_environment(&app.root);
    fs::write(
        bin.join("python"),
        b"#!/bin/sh\nprintf '%s\\n' \"$@\" > received-args\n",
    )
    .unwrap();
    app.open();
    app.click("run-dialog-add");
    app.click("run-dialog-choice-0");
    app.click("menu-row-title-0-3");
    app.field(Field::PythonEntry);
    app.visual.simulate_input("main.py");
    app.field(Field::PythonArguments);
    app.visual.simulate_input("'tiếng Việt'");
    app.click("run-dialog-ok");
    assert!(app.read(|view, _| view.run_dialog.is_none()));

    let trust = FolderTrust::load(app.root.clone(), app.support.clone())
        .persist()
        .0;
    app.update(|view, _, cx| {
        view.folder_trust = Some(trust);
        view.run_environment = Some(bin.into());
        view.sync_python_interpreters(true, cx);
    });
    crate::run_tests::wait(cx, |_| {
        app.read(|view, _| view.action_context().can_run_selected)
    });
    app.visual.dispatch_action(actions::RunSelected);
    let output = app.root.join("received-args");
    let expected = format!("{}\ntiếng Việt\n", script.display());
    crate::run_tests::wait(cx, |_| {
        fs::read_to_string(&output).is_ok_and(|value| value == expected)
    });
}

#[gpui::test]
fn an_existing_python_entry_loads_into_the_form(cx: &mut TestAppContext) {
    use tempest_run::PythonLauncher;
    let app = existing_python(cx);
    app.read(|view, _| {
        let draft = view.run_dialog.as_ref().unwrap().model.current().unwrap();
        assert_eq!(draft.kind(), Kind::Python);
        assert_eq!(draft.text(Field::PythonEntry), "pkg.app");
        assert_eq!(draft.text(Field::WorkingDirectory), "src");
        assert_eq!(
            shlex::split(draft.text(Field::PythonArguments)).unwrap(),
            ["--label", "two words", ""]
        );
        assert!(draft.python_run().unwrap().module);
        assert_eq!(draft.python_run().unwrap().launcher, PythonLauncher::Uv);
    });
}

#[gpui::test]
fn switching_script_and_module_keeps_the_text(cx: &mut TestAppContext) {
    let mut app = existing_python(cx);
    for (index, module) in [("menu-row-title-0-0", false), ("menu-row-title-0-1", true)] {
        app.click("run-dialog-python-entry-kind");
        app.click(index);
        app.read(|view, _| {
            let draft = view.run_dialog.as_ref().unwrap().model.current().unwrap();
            assert_eq!(draft.text(Field::PythonEntry), "pkg.app");
            assert_eq!(draft.python_run().unwrap().module, module);
        });
    }
}

#[gpui::test]
fn an_empty_script_or_module_is_invalid(cx: &mut TestAppContext) {
    let mut app = existing_python(cx);
    app.field(Field::PythonEntry);
    app.visual.simulate_keystrokes("cmd-a backspace");
    for (choice, expected) in [
        ("menu-row-title-0-1", Invalid::PythonModule),
        ("menu-row-title-0-0", Invalid::PythonScript),
    ] {
        app.click("run-dialog-python-entry-kind");
        app.click(choice);
        app.read(|view, _| {
            let form = view.run_dialog.as_ref().unwrap();
            assert_eq!(form.model.validate(&[], &app.root), [Err(expected)]);
        });
    }
}

#[gpui::test]
fn enter_and_tab_commit_marked_text_in_each_python_field(cx: &mut TestAppContext) {
    let mut app = existing_python(cx);
    for (field, text, updated) in [
        (Field::PythonEntry, "tiếng", "ứng_dụng"),
        (Field::PythonArguments, "một hai", "một ba"),
        (Field::WorkingDirectory, "thư mục", "thử nghiệm"),
    ] {
        mark_then_enter(&mut app, field, text);
        app.mark(updated);
        app.visual.simulate_keystrokes("tab");
        app.committed(field, updated);
        assert_eq!(
            app.read(|view, _| view.run_dialog.as_ref().unwrap().model.focus),
            Focus::Text(field),
        );
        app.visual.simulate_keystrokes("tab");
        assert_ne!(
            app.read(|view, _| view.run_dialog.as_ref().unwrap().model.focus),
            Focus::Text(field),
        );
    }
}

#[gpui::test]
fn escape_clears_only_the_composition_in_each_python_field(cx: &mut TestAppContext) {
    let mut app = existing_python(cx);
    for field in [
        Field::PythonEntry,
        Field::PythonArguments,
        Field::WorkingDirectory,
    ] {
        app.field(field);
        let text = app.read(|view, _| view.line_input.as_ref().unwrap().text());
        app.mark("tiếng");
        app.visual.simulate_keystrokes("escape");
        app.committed(field, &text);
    }
    app.visual.simulate_keystrokes("escape");
    assert!(app.read(|view, _| view.run_dialog.is_none()));
}

#[gpui::test]
fn the_python_run_dialog_scene_reaches_idle_in_both_themes(cx: &mut TestAppContext) {
    use crate::{state::python_scenes::PythonScene, tree::TreeScene};
    let scene = PythonScene::RunDialog;
    for appearance in [Appearance::Dark, Appearance::Light] {
        let mut app = Workbench::new(cx, None, appearance);
        let file = app.root.join(scene.file());
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "answer = 42\n").unwrap();
        app.update(|view, window, cx| {
            view.prepare_python_scene_driver();
            view.arrange_tree(TreeScene::Python(scene.file()), cx);
            view.arrange_python_scene(scene, window, cx);
        });
        crate::run_tests::wait(cx, |_| {
            app.read(|view, _| {
                view.web_document_ready(scene.file()) && view.can_edit_configurations()
            })
        });
        app.update(|view, window, cx| view.arrange_python_scene(scene, window, cx));
        crate::run_tests::wait(cx, |_| app.read(|view, _| view.python_scene_ready(scene)));
        for id in [
            "run-dialog-python-entry",
            "run-dialog-python-arguments",
            "run-dialog-directory",
            "run-dialog-python-entry-kind",
            "run-dialog-python-launcher",
        ] {
            assert!(app.visual.debug_bounds(id).is_some(), "{id}");
        }
        let cwd = app.visual.debug_bounds("run-dialog-directory").unwrap();
        let footer = app.visual.debug_bounds("run-dialog-ok").unwrap();
        assert!(cwd.bottom() <= footer.top());
        app.read(|view, _| {
            assert!(view.scene_caret_held());
            let entry = view.run_dialog.as_ref().unwrap().model.current().unwrap();
            assert_eq!(entry.text(Field::PythonEntry), "app");
        });
    }
}

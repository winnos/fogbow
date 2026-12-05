//! Configuration editor using the workbench's shared single-line input.
use std::{
    cell::Cell,
    collections::HashMap,
    path::{Path, PathBuf},
    rc::Rc,
    sync::LazyLock,
};

use gpui::{prelude::*, *};
use tempest_run::{
    Browser, ConfigurationFile, ConfigurationsError, Detected, Package, PythonLauncher,
    RunConfiguration, command_line, detect,
};
use tempest_text::{Buffer, SelectionSet};

use crate::{
    foundation::Foundation,
    popup::{QueryPaint, paint_query},
    state::{
        focus::FocusRegion,
        label::single_line,
        line_input::LineInput,
        measurement::Target,
        menu::Row,
        run_configs::{Invalid, Selection},
        run_dialog::{Button, Choice, Dialog, Field, Focus, Kind},
        tooltip::Rect,
    },
    theme_adapter::{ThemeAdapter, color, length, shadow, weight},
};

static BROWSER_ATTACH_PORT_PLACEHOLDER: LazyLock<String> =
    LazyLock::new(|| tempest_dap::DEFAULT_BROWSER_ATTACH_PORT.to_string());

pub(crate) const FIX_RUN_CONFIG: &str = "Fix .tempest/run.json and reopen Run Configurations.";

pub(crate) struct Form {
    pub model: Dialog,
    previous_focus: FocusRegion,
    managers: HashMap<PathBuf, Detected>,
    errors: Vec<Option<Invalid>>,
    changed: bool,
    save_error: Option<String>,
    revision: u64,
    generation: u64,
    scroll: Cell<f32>,
    anchors: Rc<Cell<[Rect; Choice::PythonLauncher as usize + 1]>>,
    pub scene: Option<crate::state::scenes::Step>,
}

impl Form {
    fn script_manager(&self) -> Option<&'static str> {
        self.model
            .current()
            .and_then(|entry| entry.package())
            .and_then(|package| self.managers.get(package))
            .map(|manager| manager.label())
    }

    fn revalidate(&mut self, packages: &[Package], root: &Path, saved: &[RunConfiguration]) {
        let draft = self.model.validate(packages, root);
        self.changed = draft.len() != saved.len()
            || draft
                .iter()
                .zip(saved)
                .any(|(draft, saved)| draft.as_ref() != Ok(saved));
        self.errors = draft.into_iter().map(Result::err).collect();
    }

    fn can_save(&self) -> bool {
        self.errors.iter().all(Option::is_none)
    }

    fn can_apply(
        &self,
        line: Option<&LineInput>,
        packages: &[Package],
        root: &Path,
        saved: &[RunConfiguration],
    ) -> bool {
        if let Focus::Text(field) = self.model.focus
            && field != Field::Port
            && let Some(line) = line.filter(|line| line.composition().is_some())
        {
            let mut preview = self.model.clone();
            preview.set_text(field, line.text());
            return preview
                .apply(packages, root)
                .is_some_and(|draft| draft != saved);
        }
        self.can_save() && self.changed
    }
}

impl Foundation {
    pub(crate) fn load_run_configurations(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        self.run_configs = Default::default();
        self.run_config_file = None;
        self.run_config_error = None;
        self.run_selector_scene = false;
        self.run_config_packages.clear();
        self.replace_angular_run_targets(Vec::new(), cx);
        let job = cx.background_spawn(async move {
            let result = ConfigurationFile::load(&root);
            let packages = tempest_run::discover_scripts(&root);
            (result, packages)
        });
        self.run_config_load = Some(cx.spawn(async move |this, cx| {
            let (result, packages) = job.await;
            let _ = this.update(cx, |this, cx| {
                this.run_config_load = None;
                this.refresh_angular_run_targets(Some(packages.clone()), cx);
                this.update_configuration_snapshot(result, packages);
                cx.notify();
            });
        }));
    }

    fn update_configuration_snapshot(
        &mut self,
        result: Result<(Vec<RunConfiguration>, ConfigurationFile), ConfigurationsError>,
        packages: Vec<Package>,
    ) {
        let selected = self.run_configs.selected;
        let saved_name = match selected {
            Some(Selection::Saved(index)) => self
                .run_configs
                .saved
                .get(index)
                .map(|entry| entry.name.as_str()),
            _ => None,
        };
        let (saved, file, error) = match result {
            Ok((saved, file)) => (saved, Some(file), None),
            Err(error) => (Vec::new(), None, Some(single_line(&error.to_string()))),
        };
        self.run_configs.selected = match selected {
            Some(Selection::Temporary(_)) => selected,
            _ => saved_name
                .and_then(|name| saved.iter().position(|entry| entry.name == name))
                .or_else(|| (!saved.is_empty()).then_some(0))
                .map(Selection::Saved),
        };
        self.run_configs.saved = saved;
        self.run_configs.load_error = error;
        self.run_config_file = file;
        self.run_config_packages = packages;
        self.recheck_run_selection();
    }

    pub(crate) fn can_edit_configurations(&self) -> bool {
        self.canonical_file_operation_root.is_some()
            && self.run_config_load.is_none()
            && !self.project_switch_waiting
            && self.pending_project.is_none()
            && !self.project_prompt_open
            && !self.quit_started
    }

    pub(crate) fn open_run_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_edit_configurations() || self.action_context().dialog_open {
            return;
        }
        let add_if_empty = self.run_menu_target;
        self.clear_menu(cx);
        let root = self.canonical_file_operation_root.clone().unwrap();
        let project = root.clone();
        let job = cx.background_spawn(async move {
            let packages = tempest_run::discover_scripts(&project);
            let managers = packages
                .iter()
                .map(|package| (package.dir.clone(), detect(&package.dir, &project)))
                .collect();
            (ConfigurationFile::load(&project), packages, managers)
        });
        self.run_config_load = Some(cx.spawn_in(window, async move |this, cx| {
            let (result, packages, managers) = job.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.run_config_load = None;
                if this.canonical_file_operation_root.as_deref() == Some(root.as_path())
                    && this.can_edit_configurations()
                {
                    this.update_configuration_snapshot(result, packages);
                    if !this.action_context().dialog_open {
                        this.show_run_dialog(add_if_empty, managers, window, cx);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn show_run_dialog(
        &mut self,
        add_if_empty: bool,
        managers: HashMap<PathBuf, Detected>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.popup.is_some() {
            self.close_popup(window, cx);
        }
        let add = add_if_empty
            && self.run_configs.selected().is_none()
            && self.run_configs.load_error.is_none();
        self.cancel_tree_edit(cx);
        self.commit_composition();
        self.clear_menu(cx);
        let root = self.canonical_file_operation_root.as_deref().unwrap();
        let selected = match self.run_configs.selected {
            Some(Selection::Saved(index)) => Some(index),
            _ => None,
        };
        let mut form = Form {
            model: Dialog::new(&self.run_configs.saved, selected, root),
            previous_focus: self.focus.owner(),
            managers,
            errors: Vec::new(),
            changed: false,
            save_error: None,
            revision: 0,
            generation: 0,
            scroll: Cell::default(),
            anchors: Rc::default(),
            scene: None,
        };
        if add {
            form.model.add(&self.run_config_packages, root);
        }
        form.revalidate(&self.run_config_packages, root, &self.run_configs.saved);
        self.run_dialog = Some(form);
        self.focus_region(FocusRegion::Query, window, cx);
        self.load_run_dialog_text(window, cx);
    }

    fn close_run_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.run_dialog.take() else {
            return;
        };
        self.clear_menu(cx);
        self.close_line_input(cx);
        self.focus_region(form.previous_focus, window, cx);
        window.notify_text_input_changed(&self.focus_handle);
    }

    pub(crate) fn sync_run_dialog_text(&mut self) {
        let (Some(form), Some(input), Some(root)) = (
            &mut self.run_dialog,
            &self.line_input,
            &self.canonical_file_operation_root,
        ) else {
            return;
        };
        if let Focus::Text(field) = form.model.focus
            && input.revision != form.revision
        {
            form.model.set_text(field, input.buffer.serialize());
            form.revision = input.revision;
            form.revalidate(&self.run_config_packages, root, &self.run_configs.saved);
        }
    }

    pub(crate) fn commit_run_dialog_mark(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.run_dialog.is_some()
            && self
                .line_input
                .as_ref()
                .is_some_and(|line| line.composition().is_some())
        {
            self.commit_composition();
            self.sync_run_dialog_text();
            self.reset_caret(cx);
            window.notify_text_input_changed(&self.focus_handle);
        }
    }

    fn load_run_dialog_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let form = self.run_dialog.as_mut().unwrap();
        let field = match form.model.focus {
            Focus::Text(field) => form.model.current().map(|entry| entry.text(field)),
            _ => None,
        };
        self.line_input = field.map(|text| {
            // Keep an invalid on-disk value in the draft until the field is edited.
            let text = text.replace(['\r', '\n', '\0'], "�");
            LineInput {
                buffer: Buffer::new(&text),
                selections: SelectionSet::caret(text.len()),
                ..LineInput::default()
            }
        });
        form.revision = 0;
        form.generation += 1;
        form.scroll.set(0.);
        self.input.line_bounds = None;
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.focus_handle);
    }

    fn change_run_dialog(
        &mut self,
        change: impl FnOnce(&mut Dialog, &[Package], &Path),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_run_dialog_mark(window, cx);
        self.sync_run_dialog_text();
        let root = self.canonical_file_operation_root.as_deref().unwrap();
        let form = self.run_dialog.as_mut().unwrap();
        change(&mut form.model, &self.run_config_packages, root);
        form.revalidate(&self.run_config_packages, root, &self.run_configs.saved);
        self.load_run_dialog_text(window, cx);
    }

    fn open_run_dialog_choice(
        &mut self,
        choice: Choice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.change_run_dialog(
            |model, _, _| model.focus = Focus::Choice(choice),
            window,
            cx,
        );
        let form = self.run_dialog.as_ref().unwrap();
        let row = |(index, label)| Row::choice(label, index);
        let rows = match choice {
            Choice::Type => ["Script", "Command", "JavaScript Debug", "Python"]
                .into_iter()
                .map(str::to_owned)
                .enumerate()
                .map(row)
                .collect::<Vec<_>>(),
            Choice::Package => self
                .run_config_packages
                .iter()
                .map(|package| {
                    package_label(
                        package,
                        self.canonical_file_operation_root.as_deref(),
                        &form.managers,
                    )
                })
                .enumerate()
                .map(row)
                .collect(),
            Choice::Script => {
                let manager = form.script_manager();
                form.model
                    .scripts(&self.run_config_packages)
                    .iter()
                    .map(|script| {
                        let name = single_line(&script.name);
                        match manager {
                            Some(manager) => format!("{name} · {manager}"),
                            None => name,
                        }
                    })
                    .enumerate()
                    .map(row)
                    .collect()
            }
            Choice::Browser => ["Chrome", "Edge"]
                .into_iter()
                .map(str::to_owned)
                .enumerate()
                .map(row)
                .collect(),
            Choice::Request => ["Launch", "Attach"]
                .into_iter()
                .map(str::to_owned)
                .enumerate()
                .map(row)
                .collect(),
            Choice::BeforeLaunch => std::iter::once("None")
                .chain(form.model.before_launch_options())
                .map(str::to_owned)
                .enumerate()
                .map(row)
                .collect(),
            Choice::PythonEntryKind => ["Script", "Module"]
                .into_iter()
                .map(str::to_owned)
                .enumerate()
                .map(row)
                .collect(),
            Choice::PythonLauncher => ["Interpreter", "uv"]
                .into_iter()
                .map(str::to_owned)
                .enumerate()
                .map(row)
                .collect(),
        };
        if !rows.is_empty() {
            self.open_choice_menu(rows, form.anchors.get()[choice as usize], cx);
        }
    }

    pub(crate) fn pick_run_dialog_choice(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(Focus::Choice(choice)) = self.run_dialog.as_ref().map(|form| form.model.focus)
        else {
            return;
        };
        self.clear_menu(cx);
        self.change_run_dialog(
            |model, packages, root| match choice {
                Choice::Type => model.set_kind(
                    match index {
                        0 => Kind::Script,
                        1 => Kind::Command,
                        2 => Kind::JavaScriptDebug,
                        3 => Kind::Python,
                        _ => return,
                    },
                    packages,
                    root,
                ),
                Choice::Package => {
                    if let Some(package) = packages.get(index) {
                        model.set_package(package);
                    }
                }
                Choice::Script => model.set_script(index, packages),
                Choice::Browser | Choice::Request | Choice::BeforeLaunch => {
                    model.set_browser_choice(choice, index)
                }
                Choice::PythonEntryKind | Choice::PythonLauncher => {
                    model.set_python_choice(choice, index)
                }
            },
            window,
            cx,
        );
    }

    fn press_run_dialog_button(
        &mut self,
        button: Button,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if button == Button::Cancel {
            self.close_run_dialog(window, cx);
            return;
        }
        if self.run_configs.load_error.is_some() {
            return;
        }
        self.commit_run_dialog_mark(window, cx);
        self.sync_run_dialog_text();
        let root = self.canonical_file_operation_root.as_deref().unwrap();
        let form = self.run_dialog.as_mut().unwrap();
        let Some(saved) = form.model.apply(&self.run_config_packages, root) else {
            return;
        };
        if button == Button::Apply && saved == self.run_configs.saved {
            form.model.bind_before_launch();
            return;
        }
        let Some(file) = &mut self.run_config_file else {
            return;
        };
        match file.save(root, &saved) {
            Ok(()) => {
                self.run_configs.saved = saved;
                self.run_configs.selected =
                    form.model.selected.map(Selection::Saved).or_else(|| {
                        (!self.run_configs.temporary.is_empty()).then_some(Selection::Temporary(0))
                    });
                self.run_configs.load_error = None;
                form.save_error = None;
                form.model.bind_before_launch();
                form.model.dirty = false;
                form.changed = false;
                self.recheck_run_selection();
                if button == Button::Ok {
                    self.close_run_dialog(window, cx);
                }
            }
            Err(error) => form.save_error = Some(single_line(&error.to_string())),
        }
        cx.notify();
    }

    pub(crate) fn run_dialog_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = &event.keystroke;
        let focus = self.run_dialog.as_ref().unwrap().model.focus;
        let marked = self
            .line_input
            .as_ref()
            .is_some_and(|line| line.composition().is_some());
        match key.key.as_str() {
            "escape" if marked => {
                self.clear_composition();
                self.reset_caret(cx);
                window.notify_text_input_changed(&self.focus_handle);
            }
            "escape" => self.close_run_dialog(window, cx),
            "enter" if marked => self.commit_run_dialog_mark(window, cx),
            "tab"
                if marked
                    && self
                        .run_dialog
                        .as_ref()
                        .unwrap()
                        .model
                        .current()
                        .is_some_and(|entry| entry.kind() == Kind::Python)
                    && matches!(
                        focus,
                        Focus::Text(
                            Field::PythonEntry | Field::PythonArguments | Field::WorkingDirectory
                        )
                    ) =>
            {
                self.commit_run_dialog_mark(window, cx);
            }
            "enter" | "space" if !matches!(focus, Focus::Text(_)) => match focus {
                Focus::Choice(choice) => self.open_run_dialog_choice(choice, window, cx),
                Focus::Button(button) => self.press_run_dialog_button(button, window, cx),
                Focus::Text(_) => unreachable!(),
            },
            "tab" => {
                self.change_run_dialog(|model, _, _| model.tab(key.modifiers.shift), window, cx)
            }
            _ if matches!(focus, Focus::Text(_)) => {
                if marked && matches!(key.key.as_str(), "up" | "down" | "pageup" | "pagedown") {
                    self.commit_run_dialog_mark(window, cx);
                }
                let handled = self.line_input_key(event, cx);
                if handled {
                    window.notify_text_input_changed(&self.focus_handle);
                }
                return handled || key.modifiers.platform || key.modifiers.control;
            }
            _ => {}
        }
        true
    }

    pub(crate) fn render_run_dialog(
        &self,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let form = self.run_dialog.as_ref()?;
        let model = &form.model;
        let s = &a.scales;
        let c = &a.theme.color;
        let mut list = div().id("run-dialog-entries").flex_1().overflow_y_scroll();
        for (index, entry) in model.entries.iter().enumerate() {
            let invalid = form.errors[index].is_some();
            list = list.child(
                div()
                    .id(("run-dialog-entry", index))
                    .h(length(s.metric.menu_row_height))
                    .px(length(s.space.step_2))
                    .flex()
                    .items_center()
                    .gap(length(s.space.step_1))
                    .rounded(length(s.radius.sm))
                    .when(model.selected == Some(index), |el| {
                        el.bg(color(c.fill_selected))
                    })
                    .when(invalid, |el| el.child(error_icon(a)))
                    .child(
                        div()
                            .min_w(length(s.space.step_0))
                            .truncate()
                            .child(single_line(&entry.name)),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.change_run_dialog(|model, _, _| model.select(index), window, cx);
                    })),
            );
        }

        let mut fields = div()
            .id("run-dialog-fields")
            .flex_1()
            .min_w(length(s.space.step_0))
            .flex()
            .flex_col()
            .gap(length(s.space.step_2))
            .overflow_y_scroll();
        if let Some(entry) = model.current() {
            let invalid = model.selected.and_then(|index| form.errors[index]);
            fields =
                fields.child(self.run_dialog_field(Field::Name, "Name", "Name", invalid, a, cx));
            let kind = entry.kind();
            fields = fields.child(
                self.run_dialog_choice(
                    Choice::Type,
                    "Type",
                    match kind {
                        Kind::Script => "Script",
                        Kind::Command => "Command",
                        Kind::JavaScriptDebug => "JavaScript Debug",
                        Kind::Python => "Python",
                    }
                    .into(),
                    None,
                    a,
                    cx,
                ),
            );
            match kind {
                Kind::Script => {
                    let selected_package = entry.package().and_then(|path| {
                        self.run_config_packages
                            .iter()
                            .find(|package| package.dir == path)
                    });
                    let package = selected_package
                        .map(|package| {
                            package_label(
                                package,
                                self.canonical_file_operation_root.as_deref(),
                                &form.managers,
                            )
                        })
                        .unwrap_or_else(|| {
                            entry.package().map_or("Select a package".into(), |path| {
                                let relative = self
                                    .canonical_file_operation_root
                                    .as_ref()
                                    .and_then(|root| path.strip_prefix(root).ok())
                                    .unwrap_or(path);
                                if relative.as_os_str().is_empty() {
                                    ".".into()
                                } else {
                                    single_line(&relative.to_string_lossy())
                                }
                            })
                        });
                    let script = entry
                        .script()
                        .filter(|script| !script.is_empty())
                        .map_or("Select a script".into(), single_line);
                    fields = fields
                        .child(self.run_dialog_choice(
                            Choice::Package,
                            "Package",
                            package,
                            invalid.filter(|error| *error == Invalid::Package),
                            a,
                            cx,
                        ))
                        .child(self.run_dialog_choice(
                            Choice::Script,
                            "Script",
                            script,
                            invalid.filter(|error| *error == Invalid::Script),
                            a,
                            cx,
                        ))
                        .children(
                            selected_package
                                .and_then(|package| {
                                    let script = entry.script()?;
                                    if !package
                                        .scripts
                                        .iter()
                                        .any(|candidate| candidate.name == script)
                                    {
                                        return None;
                                    }
                                    command_preview(
                                        form.managers.get(&package.dir).copied(),
                                        Some(script),
                                    )
                                })
                                .map(|command| {
                                    div()
                                        .debug_selector(|| "run-dialog-command-preview".into())
                                        .truncate()
                                        .text_color(color(c.text_muted))
                                        .child(command)
                                }),
                        );
                }
                Kind::Command => {
                    fields = fields
                        .child(self.run_dialog_field(
                            Field::Command,
                            "Command line",
                            "Enter a command",
                            invalid,
                            a,
                            cx,
                        ))
                        .child(self.run_dialog_field(
                            Field::WorkingDirectory,
                            "Working directory",
                            ".",
                            invalid,
                            a,
                            cx,
                        ));
                }
                Kind::JavaScriptDebug => {
                    let debug = entry.browser_debug().unwrap();
                    let browser = match debug.browser {
                        Browser::Chrome => "Chrome",
                        Browser::Edge => "Edge",
                    };
                    let column = |field| div().flex_1().min_w(length(s.space.step_0)).child(field);
                    fields = fields
                        .child(self.run_dialog_field(
                            Field::Url,
                            "URL",
                            "http://localhost:5173",
                            invalid,
                            a,
                            cx,
                        ))
                        .child(
                            div()
                                .flex()
                                .gap(length(s.space.step_2))
                                .child(column(self.run_dialog_choice(
                                    Choice::Browser,
                                    "Browser",
                                    browser.into(),
                                    None,
                                    a,
                                    cx,
                                )))
                                .child(column(self.run_dialog_choice(
                                    Choice::Request,
                                    "Request",
                                    if debug.attach { "Attach" } else { "Launch" }.into(),
                                    None,
                                    a,
                                    cx,
                                ))),
                        )
                        .child(
                            div()
                                .flex()
                                .gap(length(s.space.step_2))
                                .when(debug.attach, |row| {
                                    row.child(column(self.run_dialog_field(
                                        Field::Port,
                                        "Port",
                                        &BROWSER_ATTACH_PORT_PLACEHOLDER,
                                        invalid,
                                        a,
                                        cx,
                                    )))
                                })
                                .child(column(self.run_dialog_choice(
                                    Choice::BeforeLaunch,
                                    "Before launch",
                                    debug.before_launch.as_deref().unwrap_or("None").into(),
                                    invalid.filter(|invalid| *invalid == Invalid::BeforeLaunch),
                                    a,
                                    cx,
                                ))),
                        );
                }
                Kind::Python => {
                    let run = entry.python_run().unwrap();
                    let column = |field| div().flex_1().min_w(length(s.space.step_0)).child(field);
                    fields = fields
                        .child(
                            div()
                                .flex()
                                .gap(length(s.space.step_2))
                                .child(column(self.run_dialog_choice(
                                    Choice::PythonEntryKind,
                                    "Entry point",
                                    if run.module { "Module" } else { "Script" }.into(),
                                    None,
                                    a,
                                    cx,
                                )))
                                .child(column(
                                    self.run_dialog_choice(
                                        Choice::PythonLauncher,
                                        "Launcher",
                                        match run.launcher {
                                            PythonLauncher::Interpreter => "Interpreter",
                                            PythonLauncher::Uv => "uv",
                                        }
                                        .into(),
                                        None,
                                        a,
                                        cx,
                                    ),
                                )),
                        )
                        .child(self.run_dialog_field(
                            Field::PythonEntry,
                            if run.module { "Module" } else { "Script path" },
                            if run.module {
                                "package.module"
                            } else {
                                "src/main.py"
                            },
                            invalid,
                            a,
                            cx,
                        ))
                        .child(
                            div()
                                .flex()
                                .gap(length(s.space.step_2))
                                .child(column(self.run_dialog_field(
                                    Field::PythonArguments,
                                    "Arguments",
                                    "Optional",
                                    invalid,
                                    a,
                                    cx,
                                )))
                                .child(column(self.run_dialog_field(
                                    Field::WorkingDirectory,
                                    "Working directory",
                                    ".",
                                    invalid,
                                    a,
                                    cx,
                                ))),
                        );
                }
            }
        }
        let can_save = form.can_save() && self.run_configs.load_error.is_none();
        let can_apply = self.run_configs.load_error.is_none()
            && self
                .canonical_file_operation_root
                .as_deref()
                .is_some_and(|root| {
                    form.can_apply(
                        self.line_input.as_ref(),
                        &self.run_config_packages,
                        root,
                        &self.run_configs.saved,
                    )
                });
        let message = form.save_error.as_ref().cloned().or_else(|| {
            self.run_configs
                .load_error
                .as_ref()
                .map(|error| format!("{FIX_RUN_CONFIG} {error}"))
        });
        Some(
            div()
                .id("run-dialog-scrim")
                .absolute()
                .inset(length(s.space.step_0))
                .size_full()
                .occlude()
                .bg(color(c.surface_scrim))
                .flex()
                .items_center()
                .justify_center()
                .p(length(s.space.step_4))
                .child(
                    div()
                        .id("run-dialog")
                        .debug_selector(|| "run-dialog".into())
                        .w(length(s.metric.run_dialog_width))
                        .h(length(s.metric.run_dialog_height))
                        .max_w_full()
                        .max_h_full()
                        .p(length(s.space.step_5))
                        .rounded(length(s.radius.lg))
                        .bg(color(c.surface_overlay))
                        .shadow(shadow(a.theme.shadow.dialog))
                        .border(length(a.theme.shadow.dialog.ring.width))
                        .border_color(color(a.theme.shadow.dialog.ring.color))
                        .flex()
                        .flex_col()
                        .gap(length(s.space.step_4))
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(length(s.typography.ui_lg.size))
                                .font_weight(weight(&s.typography.ui_md_strong))
                                .child("Run Configurations"),
                        )
                        .when_some(message, |el, message| {
                            el.child(
                                div()
                                    .id("run-dialog-file-error")
                                    .debug_selector(|| "run-dialog-file-error".into())
                                    .text_color(color(c.diag_error))
                                    .child(format!(".tempest/run.json — {message}")),
                            )
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_h(length(s.space.step_0))
                                .flex()
                                .gap(length(s.space.step_4))
                                .child(
                                    div()
                                        .w(length(s.metric.run_dialog_list_width))
                                        .flex_shrink_0()
                                        .flex()
                                        .flex_col()
                                        .p(length(s.space.step_1))
                                        .bg(color(c.surface_editor))
                                        .rounded(length(s.radius.sm))
                                        .border(length(s.border.hairline))
                                        .border_color(color(c.border_subtle))
                                        .child(
                                            div()
                                                .flex()
                                                .gap(length(s.space.step_1))
                                                .border_b(length(s.border.hairline))
                                                .border_color(color(c.border_subtle))
                                                .pb(length(s.space.step_1))
                                                .mb(length(s.space.step_1))
                                                .child(self.run_dialog_list_button(true, a, cx))
                                                .child(self.run_dialog_list_button(false, a, cx)),
                                        )
                                        .child(list),
                                )
                                .child(fields),
                        )
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap(length(s.space.step_2))
                                .child(self.run_dialog_button(
                                    Button::Cancel,
                                    "Cancel",
                                    true,
                                    a,
                                    cx,
                                ))
                                .child(self.run_dialog_button(
                                    Button::Apply,
                                    "Apply",
                                    can_apply,
                                    a,
                                    cx,
                                ))
                                .child(self.run_dialog_button(Button::Ok, "OK", can_save, a, cx)),
                        ),
                )
                .into_any_element(),
        )
    }

    fn run_dialog_list_button(
        &self,
        add: bool,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let s = &a.scales;
        let c = &a.theme.color;
        let enabled = add || self.run_dialog.as_ref().unwrap().model.current().is_some();
        let id = if add {
            "run-dialog-add"
        } else {
            "run-dialog-remove"
        };
        div()
            .id(id)
            .debug_selector(move || id.into())
            .size(length(s.metric.toolbar_button_width))
            .flex()
            .items_center()
            .justify_center()
            .child(
                svg()
                    .path(if add {
                        "icons/plus.svg"
                    } else {
                        "icons/minus.svg"
                    })
                    .debug_selector(move || format!("{id}-icon"))
                    .size(length(s.metric.icon_md))
                    .text_color(color(if enabled {
                        c.text_secondary
                    } else {
                        c.text_disabled
                    })),
            )
            .when(enabled, |el| {
                el.cursor_pointer()
                    .hover(|style| style.bg(color(c.fill_active)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.change_run_dialog(
                            |model, packages, root| {
                                if add {
                                    model.add(packages, root);
                                } else {
                                    model.remove();
                                }
                            },
                            window,
                            cx,
                        );
                    }))
            })
    }

    fn run_dialog_button(
        &self,
        button: Button,
        label: &'static str,
        enabled: bool,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let s = &a.scales;
        let c = &a.theme.color;
        let focused = self.run_dialog.as_ref().unwrap().model.focus == Focus::Button(button);
        let primary = enabled && button == Button::Ok;
        let id = match button {
            Button::Cancel => "run-dialog-cancel",
            Button::Apply => "run-dialog-apply",
            Button::Ok => "run-dialog-ok",
        };
        div()
            .id(id)
            .debug_selector(move || id.into())
            .h(length(s.metric.button_height))
            .min_w(length(s.metric.button_min_width))
            .flex()
            .items_center()
            .justify_center()
            .rounded(length(s.radius.md))
            .border(length(s.border.hairline))
            .border_color(color(if focused {
                c.focus_ring
            } else if primary {
                c.accent_base
            } else if enabled && button == Button::Apply {
                c.border_strong
            } else {
                c.border_default
            }))
            .when(primary, |el| el.bg(color(c.accent_base)))
            .text_color(color(if primary {
                c.text_on_accent
            } else if enabled {
                c.text_primary
            } else {
                c.text_disabled
            }))
            .when(enabled, |el| {
                el.cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.press_run_dialog_button(button, window, cx);
                    }))
            })
            .child(label)
    }

    fn run_dialog_field(
        &self,
        field: Field,
        label: &'static str,
        placeholder: &'static str,
        invalid: Option<Invalid>,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Div {
        let form = self.run_dialog.as_ref().unwrap();
        let focused = form.model.focus == Focus::Text(field);
        let invalid = invalid.filter(|invalid| {
            matches!(
                (field, invalid),
                (Field::Name, Invalid::Name | Invalid::DuplicateName)
                    | (Field::Command, Invalid::Command)
                    | (Field::WorkingDirectory, Invalid::WorkingDirectory)
                    | (Field::Url, Invalid::Url)
                    | (Field::Port, Invalid::Port)
                    | (
                        Field::PythonEntry,
                        Invalid::PythonScript | Invalid::PythonModule
                    )
                    | (Field::PythonArguments, Invalid::PythonArguments)
            )
        });
        let s = &a.scales;
        let id = match field {
            Field::Name => "run-dialog-name",
            Field::Command => "run-dialog-command",
            Field::WorkingDirectory => "run-dialog-directory",
            Field::Url => "run-dialog-url",
            Field::Port => "run-dialog-port",
            Field::PythonEntry => "run-dialog-python-entry",
            Field::PythonArguments => "run-dialog-python-arguments",
        };
        let mut control = field_control(focused, invalid, a)
            .id(id)
            .debug_selector(move || id.into())
            .cursor(CursorStyle::IBeam)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    if this.run_dialog.as_ref().unwrap().model.focus == Focus::Text(field) {
                        this.query_pointer(
                            event.position,
                            event.modifiers.shift,
                            event.click_count,
                            window,
                            cx,
                        );
                        window.notify_text_input_changed(&this.focus_handle);
                    } else {
                        this.change_run_dialog(
                            |model, _, _| model.focus = Focus::Text(field),
                            window,
                            cx,
                        );
                    }
                    cx.stop_propagation();
                }),
            );
        if focused && self.dialog.is_none() {
            let owner = cx.entity();
            control = control.child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        let focus = owner.read(cx).focus_handle.clone();
                        let Some(text_bounds) = owner.update(cx, |view, cx| {
                            let form = view.run_dialog.as_ref()?;
                            let input = view.line_input.as_ref()?;
                            let text_bounds = paint_query(
                                view,
                                QueryPaint {
                                    input,
                                    placeholder,
                                    scroll: &form.scroll,
                                    target: Target::LineInput {
                                        session: form.generation,
                                        revision: input.revision,
                                        generation: view.input.composition_generation,
                                    },
                                },
                                bounds,
                                window,
                                cx,
                            );
                            view.input.line_bounds = Some(text_bounds);
                            Some(text_bounds)
                        }) else {
                            return;
                        };
                        window.handle_input(
                            &focus,
                            ElementInputHandler::new(text_bounds, owner),
                            cx,
                        );
                    },
                )
                .size_full(),
            );
        } else {
            let text = form.model.current().unwrap().text(field);
            control = control
                .px(length(s.metric.picker_input_padding_x))
                .when(text.is_empty(), |el| {
                    el.text_color(color(a.theme.color.text_muted))
                })
                .child(div().truncate().child(if text.is_empty() {
                    placeholder.into()
                } else {
                    text.replace(['\r', '\n', '\0'], "�")
                }));
        }
        labelled(label, control, invalid, a)
    }

    fn run_dialog_choice(
        &self,
        choice: Choice,
        label: &'static str,
        value: String,
        invalid: Option<Invalid>,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Div {
        let form = self.run_dialog.as_ref().unwrap();
        let anchors = form.anchors.clone();
        let s = &a.scales;
        let control = field_control(form.model.focus == Focus::Choice(choice), invalid, a)
            .id(("run-dialog-choice", choice as usize))
            .debug_selector(move || match choice {
                Choice::Browser => "run-dialog-browser".into(),
                Choice::Request => "run-dialog-request".into(),
                Choice::BeforeLaunch => "run-dialog-before-launch".into(),
                Choice::PythonEntryKind => "run-dialog-python-entry-kind".into(),
                Choice::PythonLauncher => "run-dialog-python-launcher".into(),
                _ => format!("run-dialog-choice-{}", choice as usize),
            })
            .relative()
            .cursor_pointer()
            .justify_between()
            .px(length(s.metric.picker_input_padding_x))
            .child(
                div()
                    .when(choice == Choice::Script, |el| el.flex_1())
                    .min_w(length(s.space.step_0))
                    .truncate()
                    .child(value),
            )
            .when_some(
                (choice == Choice::Script)
                    .then(|| form.script_manager())
                    .flatten(),
                |el, manager| {
                    el.child(
                        div()
                            .debug_selector(|| "run-dialog-script-manager".into())
                            .flex_shrink_0()
                            .px(length(s.space.step_2))
                            .text_color(color(a.theme.color.text_muted))
                            .child(manager),
                    )
                },
            )
            .child(
                svg()
                    .path("icons/chevron-down.svg")
                    .debug_selector(move || {
                        format!("run-dialog-choice-chevron-{}", choice as usize)
                    })
                    .size(length(s.metric.icon_sm))
                    .flex_shrink_0()
                    .text_color(color(a.theme.color.text_primary)),
            )
            .child(
                canvas(
                    move |bounds, _, _| {
                        let mut rects = anchors.get();
                        rects[choice as usize] = Rect {
                            x: bounds.origin.x.into(),
                            y: bounds.origin.y.into(),
                            width: bounds.size.width.into(),
                            height: bounds.size.height.into(),
                        };
                        anchors.set(rects);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset(length(s.space.step_0))
                .size_full(),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_run_dialog_choice(choice, window, cx)
            }));
        labelled(label, control, invalid, a)
    }
}

fn package_label(
    package: &Package,
    root: Option<&Path>,
    managers: &HashMap<PathBuf, Detected>,
) -> String {
    let relative = root
        .and_then(|root| package.dir.strip_prefix(root).ok())
        .unwrap_or(&package.dir);
    let fallback = if relative.as_os_str().is_empty() {
        ".".into()
    } else {
        relative.to_string_lossy()
    };
    let name = single_line(
        package
            .name
            .as_deref()
            .filter(|name| !name.is_empty())
            .unwrap_or(&fallback),
    );
    if let Some(manager) = managers.get(&package.dir) {
        format!("{name} · {}", manager.label())
    } else {
        name
    }
}

pub(crate) fn command_preview(manager: Option<Detected>, script: Option<&str>) -> Option<String> {
    let (program, args) = command_line(manager?.manager, script?)?;
    let words = std::iter::once(program).chain(
        args.iter()
            .map(|arg| arg.to_str().expect("script command arguments are UTF-8")),
    );
    shlex::try_join(words)
        .ok()
        .map(|command| single_line(&command))
}

fn field_control(focused: bool, invalid: Option<Invalid>, a: &ThemeAdapter) -> Div {
    let s = &a.scales;
    let c = &a.theme.color;
    div()
        .h(length(s.metric.button_height))
        .w_full()
        .flex()
        .items_center()
        .bg(color(c.surface_editor))
        .rounded(length(s.radius.sm))
        .border(length(s.border.hairline))
        .border_color(color(if invalid.is_some() {
            c.diag_error
        } else if focused {
            c.focus_ring
        } else {
            c.border_subtle
        }))
}

fn labelled(
    label: &'static str,
    control: Stateful<Div>,
    invalid: Option<Invalid>,
    a: &ThemeAdapter,
) -> Div {
    let s = &a.scales;
    div()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .gap(length(s.space.step_0_5))
        .child(
            div()
                .text_color(color(a.theme.color.text_secondary))
                .child(label),
        )
        .child(control)
        .when_some(invalid, |el, invalid| {
            el.child(
                div()
                    .debug_selector(|| "run-dialog-invalid".into())
                    .flex()
                    .items_center()
                    .gap(length(s.space.step_1))
                    .text_size(length(s.typography.ui_sm.size))
                    .text_color(color(a.theme.color.diag_error))
                    .child(error_icon(a))
                    .child(invalid.message()),
            )
        })
}

fn error_icon(a: &ThemeAdapter) -> Svg {
    svg()
        .path("icons/circle-x.svg")
        .size(length(a.scales.metric.icon_sm))
        .flex_shrink_0()
        .text_color(color(a.theme.color.diag_error))
}

impl Foundation {
    pub(crate) fn arrange_run_dialog_scene(
        &mut self,
        step: crate::state::scenes::Step,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        use crate::state::scenes::Step;
        use tempest_run::{RunConfiguration, Script, Target};

        if self
            .run_dialog
            .as_ref()
            .is_some_and(|form| form.scene == Some(step))
        {
            return self.dialog.is_none() && self.input.line_bounds.is_some();
        }
        if !self.can_edit_configurations() || self.dialog.is_some() {
            return false;
        }
        let root = self.canonical_file_operation_root.clone().unwrap();
        let package = self
            .run_config_packages
            .iter()
            .find(|package| package.scripts.iter().any(|script| script.name == "dev"))
            .cloned()
            .unwrap_or_else(|| Package {
                dir: root.clone(),
                name: Some("ts-sample".into()),
                scripts: vec![Script {
                    name: "dev".into(),
                    command: "vite".into(),
                }],
            });
        let package_dir = package.dir.clone();
        self.run_config_packages = vec![package];
        self.run_configs.saved = vec![
            RunConfiguration {
                name: "dev".into(),
                target: Target::Script {
                    package_dir,
                    script: "dev".into(),
                },
            },
            RunConfiguration {
                name: "Type check".into(),
                target: Target::Command {
                    line: if step == Step::RunDialogCommandInvalid {
                        String::new()
                    } else {
                        "npm run typecheck".into()
                    },
                    cwd: root.clone(),
                },
            },
        ];
        let invalid = step == Step::RunDialogCommandInvalid;
        self.run_configs.selected = Some(Selection::Saved(usize::from(invalid)));
        let managers = self
            .run_config_packages
            .iter()
            .map(|package| (package.dir.clone(), detect(&package.dir, &root)))
            .collect();
        self.show_run_dialog(false, managers, window, cx);
        let form = self.run_dialog.as_mut().unwrap();
        form.scene = Some(step);
        if invalid {
            self.change_run_dialog(
                |model, _, _| model.focus = Focus::Text(Field::Command),
                window,
                cx,
            );
        } else if step == Step::RunDialogTelex {
            self.replace_and_mark_text_in_range(Some(0..3), "chạy thử", None, window, cx);
        }
        false
    }

    pub(crate) fn arrange_python_run_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use tempest_run::{PythonEntry, PythonRun, Target};

        if self.run_dialog.is_some() || !self.can_edit_configurations() || self.dialog.is_some() {
            return;
        }
        let root = self.canonical_file_operation_root.as_ref().unwrap();
        self.run_configs.saved = vec![RunConfiguration {
            name: "App".into(),
            target: Target::Python(Box::new(PythonRun {
                entry: PythonEntry::Module("app".into()),
                args: vec!["--label".into(), "two words".into()],
                cwd: root.join("src"),
                launcher: PythonLauncher::Interpreter,
                interpreter: None,
            })),
        }];
        self.run_configs.selected = Some(Selection::Saved(0));
        self.show_run_dialog(false, HashMap::new(), window, cx);
        self.change_run_dialog(
            |model, _, _| model.focus = Focus::Text(Field::PythonEntry),
            window,
            cx,
        );
    }

    pub(crate) fn arrange_manager_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(form) = &self.run_dialog else {
            self.open_run_dialog(window, cx);
            return false;
        };
        let Some(entry) = form.model.current() else {
            return false;
        };
        let manager = entry
            .package()
            .and_then(|path| form.managers.get(path))
            .copied();
        let ready = manager.is_some_and(|detected| detected.label() == "Yarn Berry")
            && command_preview(manager, entry.script()).as_deref() == Some("yarn run build")
            && form.anchors.get()[Choice::Package as usize].width > 0.;
        self.hold_scene_caret(cx);
        ready
    }
}

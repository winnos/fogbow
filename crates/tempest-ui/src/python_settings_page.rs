use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
};

use gpui::{prelude::*, *};
use tempest_lsp::{
    discovery::{Discovery, Found},
    lifecycle::State,
    python as lsp_python,
    web::ServerKind,
};
use tempest_python::{
    detect::{Interpreter, Source, project_relative},
    tools,
};
use tempest_text::{Buffer, SelectionSet};

use crate::{
    clipboard_history,
    commit_panel::{Check, checkbox},
    foundation::Foundation,
    popup::{QueryPaint, paint_query},
    settings_dialog::{page_heading, settings_button},
    state::{
        dialog::Dialog,
        line_input::LineInput,
        measurement::Target,
        python::{Hint, debugpy_hint, label, pytest_hint, requires_trust},
        settings::Settings,
        settings_dialog::Page,
        settings_write::{edit_python_conda_path, edit_python_flag},
    },
    theme_adapter::{ThemeAdapter, color, length},
    typescript::SettingWrite,
};

pub(crate) struct Tools {
    interpreter: Option<PathBuf>,
    trusted: bool,
    basedpyright: Discovery,
    ruff: Discovery,
    debugpy: Option<PathBuf>,
    pytest: Option<PathBuf>,
}

#[cfg(test)]
#[path = "python_settings_page_tests.rs"]
mod tests;

impl Tools {
    pub(crate) fn discover(
        root: &Path,
        interpreter: Option<&Path>,
        trusted: bool,
        path: &OsStr,
    ) -> Self {
        let bin = interpreter.and_then(Path::parent);
        Self {
            interpreter: interpreter.map(Path::to_owned),
            trusted,
            basedpyright: lsp_python::discover(root, bin, trusted, path),
            ruff: lsp_python::discover_ruff(root, bin, trusted, path),
            debugpy: interpreter.and_then(|path| tools::module_path(path, "debugpy")),
            pytest: interpreter.and_then(|path| tools::module_path(path, "pytest")),
        }
    }
}

struct Setting {
    key: &'static str,
    title: &'static str,
    enabled: fn(&Settings) -> bool,
}

const BASEDPYRIGHT: Setting = Setting {
    key: "python.languageServer.enabled",
    title: "Python language server enabled",
    enabled: |settings| settings.python_language_server_enabled,
};
const RUFF: Setting = Setting {
    key: "ruff.enabled",
    title: "Ruff enabled",
    enabled: |settings| settings.ruff_enabled,
};
const REFORMAT: Setting = Setting {
    key: "actionsOnSave.reformatPython",
    title: "Reformat with Ruff on save",
    enabled: |settings| settings.actions_on_save_reformat_python,
};

struct ToolStatus {
    detail: String,
    command: Option<String>,
}

impl ToolStatus {
    fn detail(detail: impl Into<String>) -> Self {
        Self {
            detail: detail.into(),
            command: None,
        }
    }

    fn hint(hint: Hint) -> Self {
        Self {
            detail: hint.reason,
            command: Some(hint.command),
        }
    }
}

impl Foundation {
    pub(crate) fn load_python_settings(&mut self, cx: &mut Context<Self>) {
        let text = &self.settings.python_conda_environment_path;
        let dialog = self.settings_dialog.as_mut().unwrap();
        dialog.conda_path = LineInput {
            buffer: Buffer::new(text),
            selections: SelectionSet::caret(text.len()),
            ..LineInput::default()
        };
        dialog.conda_scroll.set(0.);
        dialog.conda_error = None;
        self.sync_python_interpreters(true, cx);
    }

    pub(crate) fn apply_python_conda_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.python_trust() != Some(true) {
            return;
        }
        let dialog = self.settings_dialog.as_ref().unwrap();
        if dialog.conda_path.composition().is_some() {
            return;
        }
        let path = dialog.conda_path.buffer.serialize();
        let result = self.write_setting(
            |source| edit_python_conda_path(source, &path),
            SettingWrite::Setting("the conda environment path"),
            cx,
        );
        if result.is_ok() {
            self.sync_python_interpreters(true, cx);
        }
        self.settings_dialog.as_mut().unwrap().conda_error = result
            .err()
            .map(|(title, detail)| format!("{title}. {detail}"));
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    pub(crate) fn python_settings_page(&self, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let s = &a.scales;
        div()
            .id("settings-python-page")
            .debug_selector(|| "settings-python-page".into())
            .flex()
            .flex_col()
            .gap(length(s.space.step_3))
            .child(page_heading("Python", a))
            .child(self.python_interpreter_rows(a, cx))
            .child(self.python_conda_field(a, cx))
            .child(self.python_tool_rows(a, cx))
            .child(self.python_setting_toggle(REFORMAT, a, cx))
            .into_any_element()
    }

    fn python_interpreter_rows(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Div {
        let s = &a.scales;
        let mut section = div()
            .flex()
            .flex_col()
            .gap(length(s.space.step_1))
            .child(page_heading("Interpreter", a));
        let Some(root) = self.project_root.as_deref() else {
            return section.child("Open a project to choose an interpreter");
        };
        if self.python.model.entries.is_empty() {
            section = section.child("No Python interpreter detected");
        }
        section.children(self.python.model.entries.iter().enumerate().map(
            |(index, interpreter)| {
                let path = interpreter.path.clone();
                let trusted =
                    self.python_trust() == Some(true) || !requires_trust(root, interpreter);
                let enabled = trusted && interpreter.selectable().is_some();
                let selected = path.is_some() && path == self.python.model.selected;
                let suffix = interpreter
                    .unavailable
                    .as_ref()
                    .map(|state| state.reason)
                    .or_else(|| (!trusted).then_some("Needs trust"));
                let detail = path
                    .as_deref()
                    .map(|path| project_relative(root, path).display().to_string());
                div()
                    .id(("settings-python-interpreter", index))
                    .debug_selector(move || format!("settings-python-interpreter-{index}"))
                    .flex()
                    .items_center()
                    .gap(length(s.space.step_1))
                    .px(length(s.space.step_1))
                    .min_h(length(s.metric.tree_row_height))
                    .rounded(length(s.radius.sm))
                    .when(selected, |el| el.bg(color(a.theme.color.fill_selected)))
                    .when(enabled && !selected, |el| {
                        el.hover(|el| el.bg(color(a.theme.color.fill_hover)))
                    })
                    .child(label(interpreter))
                    .when_some(detail, |el, path| {
                        el.child(
                            div()
                                .text_color(color(a.theme.color.text_secondary))
                                .truncate()
                                .child(path),
                        )
                    })
                    .when_some(suffix, |el, reason| {
                        el.child(
                            div()
                                .text_color(color(a.theme.color.text_muted))
                                .child(reason),
                        )
                    })
                    .when(enabled, |el| {
                        let path = path.clone().unwrap();
                        el.cursor_pointer()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if this.can_select_python_interpreter(&path) {
                                    this.commit_composition();
                                    this.select_python_interpreter(&path, cx);
                                    window.notify_text_input_changed(&this.focus_handle);
                                }
                            }))
                    })
            },
        ))
    }

    fn python_conda_field(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Div {
        let dialog = self.settings_dialog.as_ref().unwrap();
        let trusted = self.python_trust() == Some(true);
        let s = &a.scales;
        let c = &a.theme.color;
        let owner = cx.entity();
        let input = div()
            .id("settings-python-conda-path")
            .debug_selector(|| "settings-python-conda-path".into())
            .flex_1()
            .min_w(length(s.space.step_0))
            .h(length(s.metric.button_height))
            .rounded(length(s.radius.sm))
            .border(length(s.border.hairline))
            .border_color(color(if dialog.conda_error.is_some() {
                c.diag_error
            } else if trusted {
                c.focus_ring
            } else {
                c.border_subtle
            }))
            .bg(color(c.surface_editor))
            .when(!trusted, |el| {
                el.px(length(s.space.step_1))
                    .text_color(color(c.text_muted))
                    .child(div().truncate().child(dialog.conda_path.text()))
            })
            .when(trusted, |el| {
                el.cursor(CursorStyle::IBeam)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, window, cx| {
                            this.query_pointer(
                                event.position,
                                event.modifiers.shift,
                                event.click_count,
                                window,
                                cx,
                            );
                            window.notify_text_input_changed(&this.focus_handle);
                            cx.stop_propagation();
                        }),
                    )
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |bounds, _, window, cx| {
                                let (focus, bounds) = owner.update(cx, |view, cx| {
                                    let dialog = view.settings_dialog.as_ref().unwrap();
                                    let bounds = paint_query(
                                        view,
                                        QueryPaint {
                                            input: &dialog.conda_path,
                                            placeholder: "Path to a conda environment",
                                            scroll: &dialog.conda_scroll,
                                            target: Target::LineInput {
                                                session: view.popup_generation,
                                                revision: dialog.conda_path.revision,
                                                generation: view.input.composition_generation,
                                            },
                                        },
                                        bounds,
                                        window,
                                        cx,
                                    );
                                    view.input.line_bounds = Some(bounds);
                                    (view.focus_handle.clone(), bounds)
                                });
                                window.handle_input(
                                    &focus,
                                    ElementInputHandler::new(bounds, owner),
                                    cx,
                                );
                            },
                        )
                        .size_full(),
                    )
            });
        div()
            .flex()
            .flex_col()
            .gap(length(s.space.step_1))
            .child(page_heading("Conda environment path", a))
            .child(
                div()
                    .flex()
                    .gap(length(s.space.step_2))
                    .child(input)
                    .child(settings_button(
                        "settings-python-conda-apply",
                        "Apply",
                        trusted,
                        a,
                        cx,
                        |this, window, cx| {
                            this.commit_composition();
                            this.apply_python_conda_path(window, cx);
                        },
                    )),
            )
            .when(!trusted, |el| {
                el.child(
                    div()
                        .text_color(color(c.text_muted))
                        .child("Trust a folder to change its interpreter path"),
                )
            })
            .when_some(dialog.conda_error.clone(), |el, error| {
                el.child(div().text_color(color(c.diag_error)).child(error))
            })
    }

    fn python_tool_rows(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Div {
        let s = &a.scales;
        let c = &a.theme.color;
        let mut section = div()
            .flex()
            .flex_col()
            .gap(length(s.space.step_1))
            .child(page_heading("Tools", a))
            .child(self.python_setting_toggle(BASEDPYRIGHT, a, cx))
            .child(self.python_setting_toggle(RUFF, a, cx));
        let Some(root) = self.project_root.as_deref() else {
            return section.child("Open a project to see tool status");
        };
        let interpreter = self.python.model.current();
        let trusted = self.python_trust() == Some(true);
        let snapshot = self.python.tools.as_ref().filter(|tools| {
            tools.trusted == trusted
                && tools.interpreter.as_ref() == self.python.model.selected.as_ref()
        });
        let checks = [
            (
                "basedpyright",
                "settings-python-copy-basedpyright",
                self.python_server_tool(
                    ServerKind::Python,
                    BASEDPYRIGHT,
                    "basedpyright",
                    snapshot.map(|tools| &tools.basedpyright),
                    root,
                ),
            ),
            (
                "Ruff",
                "settings-python-copy-ruff",
                self.python_server_tool(
                    ServerKind::Ruff,
                    RUFF,
                    "ruff",
                    snapshot.map(|tools| &tools.ruff),
                    root,
                ),
            ),
            (
                "debugpy",
                "settings-python-copy-debugpy",
                self.python_module_tool("debugpy", interpreter, snapshot, root),
            ),
            (
                "pytest",
                "settings-python-copy-pytest",
                self.python_module_tool("pytest", interpreter, snapshot, root),
            ),
        ];
        section = section.children(checks.map(|(title, id, status)| {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(length(s.space.step_1))
                .child(title)
                .child(div().text_color(color(c.text_muted)).child(status.detail))
                .when_some(status.command, |el, command| {
                    el.child(
                        div()
                            .font_family(a.code_family())
                            .text_size(length(s.typography.code_sm.size))
                            .line_height(length(s.typography.code_sm.line))
                            .px(length(s.space.step_1))
                            .rounded(length(s.radius.sm))
                            .bg(color(c.surface_chrome))
                            .child(command.clone()),
                    )
                    .child(settings_button(
                        id,
                        "Copy",
                        true,
                        a,
                        cx,
                        move |this, window, cx| {
                            this.commit_composition();
                            window.notify_text_input_changed(&this.focus_handle);
                            clipboard_history::write(
                                ClipboardItem::new_string(command.clone()),
                                cx,
                            );
                            cx.notify();
                        },
                    ))
                })
        }));
        section
    }

    fn python_server_tool(
        &self,
        kind: ServerKind,
        setting: Setting,
        name: &str,
        discovery: Option<&Discovery>,
        root: &Path,
    ) -> ToolStatus {
        if !(setting.enabled)(&self.settings) {
            return ToolStatus::detail("Disabled");
        }
        if kind == ServerKind::Python && self.python_trust() != Some(true) {
            return ToolStatus::detail(lsp_python::TRUST_REQUIRED);
        }
        match discovery {
            Some(Discovery::Found(found)) => {
                let phase = match self.web_server_state(kind) {
                    Some(State::Starting) => "Starting",
                    Some(State::Ready { .. }) => "Running",
                    Some(State::NotFound(_) | State::Stopped(_)) => "Failed to start",
                    None => "Not started",
                };
                let path = project_relative(root, &found.command).display();
                ToolStatus::detail(format!("{path} · {phase}"))
            }
            Some(Discovery::NotFound(reason))
                if reason == lsp_python::MISSING || reason == lsp_python::RUFF_MISSING =>
            {
                let selected = self.python.model.selected.as_deref();
                if kind == ServerKind::Python {
                    return ToolStatus::hint(Hint {
                        reason: reason.clone(),
                        command: crate::state::python::basedpyright_install_command(root, selected),
                    });
                }
                let manager = tools::manager(root);
                if selected.is_none() && manager == tools::Manager::Pip {
                    return ToolStatus::detail(reason);
                }
                ToolStatus::hint(Hint {
                    reason: reason.clone(),
                    command: tools::install_command(
                        manager,
                        name,
                        root,
                        selected.unwrap_or_else(|| Path::new("python3")),
                    ),
                })
            }
            Some(Discovery::NotFound(reason)) => ToolStatus::detail(reason),
            None if self.power_save() => ToolStatus::detail("Tool detection is paused"),
            None => ToolStatus::detail("Checking availability"),
        }
    }

    fn python_module_tool(
        &self,
        name: &str,
        interpreter: Option<&Interpreter>,
        snapshot: Option<&Tools>,
        root: &Path,
    ) -> ToolStatus {
        let Some(entry) = interpreter else {
            return ToolStatus::detail("No interpreter selected");
        };
        let path = entry.selectable().unwrap();
        let debug = name == "debugpy";
        let missing = || {
            if debug {
                debugpy_hint(root, path, entry.source.label())
            } else {
                pytest_hint(
                    root,
                    path,
                    "pytest is not installed in the selected interpreter",
                )
            }
        };
        if debug && self.python.debugpy.get(path) == Some(&false) {
            return ToolStatus::hint(missing());
        }
        let Some(snapshot) = snapshot else {
            return ToolStatus::detail(if self.power_save() {
                "Tool detection is paused"
            } else {
                "Checking availability"
            });
        };
        let location = if debug {
            &snapshot.debugpy
        } else {
            &snapshot.pytest
        };
        if let Some(location) = location {
            return ToolStatus::detail(project_relative(root, location).display().to_string());
        }
        if debug && entry.source == Source::System {
            return ToolStatus::detail("Checked when you start Debug");
        }
        if !debug && !crate::python_tests::is_venv(path) {
            return ToolStatus::detail(if self.pytest_confirmed(path) {
                "Available in the selected interpreter"
            } else {
                "Checked when you run tests"
            });
        }
        ToolStatus::hint(missing())
    }

    fn python_setting_toggle(
        &self,
        setting: Setting,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let enabled = (setting.enabled)(&self.settings);
        div()
            .id(setting.key)
            .debug_selector(move || setting.key.into())
            .flex()
            .items_center()
            .gap(length(a.scales.space.step_1))
            .cursor_pointer()
            .child(checkbox(
                setting.key,
                if enabled { Check::On } else { Check::Off },
                true,
                a,
            ))
            .child(setting.title)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.commit_composition();
                window.notify_text_input_changed(&this.focus_handle);
                let enabled = !(setting.enabled)(&this.settings);
                if let Err((title, detail)) = this.write_setting(
                    |source| edit_python_flag(source, setting.key, enabled),
                    SettingWrite::Setting(setting.title),
                    cx,
                ) {
                    this.replace_dialog(Some(Dialog::notice(title.into(), detail)));
                }
                cx.notify();
            }))
    }

    pub(crate) fn arrange_python_settings_scene(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings_dialog.is_none() {
            let root = self.project_root.as_ref().unwrap();
            let path = root.join(".venv/bin/python");
            self.python.debugpy.insert(path.clone(), false);
            self.python.model.replace(vec![Interpreter {
                source: Source::DotVenv,
                path: Some(path.clone()),
                version: Some("3.12".into()),
                unavailable: None,
            }]);
            self.python.tools = Some(Tools {
                interpreter: Some(path),
                trusted: true,
                basedpyright: Discovery::Found(Found {
                    command: root.join(".venv/bin/basedpyright-langserver"),
                    tsserver_path: None,
                    forced_tsserver_path: None,
                }),
                ruff: Discovery::NotFound(lsp_python::RUFF_MISSING.into()),
                debugpy: None,
                pytest: Some(root.join(".venv/lib/python3.12/site-packages/pytest")),
            });
            self.open_settings_dialog(Page::Python, window, cx);
        }
        self.hold_scene_caret(cx);
    }
}

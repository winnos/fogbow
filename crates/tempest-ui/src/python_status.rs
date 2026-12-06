use std::{
    cell::Cell,
    path::{Path, PathBuf},
    rc::Rc,
};

use gpui::{prelude::*, *};
use tempest_lsp::web::ServerKind;
use tempest_python::detect::project_relative;

use crate::{
    actions,
    foundation::Foundation,
    state::{
        actions::{ActionContext, ActionId},
        menu::{MenuState, Row},
        python::{label, requires_trust},
        tooltip::Rect,
    },
    theme_adapter::{ThemeAdapter, color, length},
};

const PYTHON_SERVERS: [ServerKind; 2] = [ServerKind::Python, ServerKind::Ruff];

#[derive(Default)]
pub(crate) struct Widget {
    pub(crate) bounds: Rc<Cell<Rect>>,
    generation: Option<usize>,
    commands: Vec<Command>,
}

#[derive(Clone)]
enum Command {
    Select(PathBuf),
    Copy(String),
    RestartServers,
}

pub(crate) fn is_python(path: &std::path::Path) -> bool {
    tempest_syntax::language_for_path(path).is_some_and(|language| language.id == "python")
}

pub(crate) fn register(
    el: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    el.when(
        ActionId::PythonInterpreterMenu
            .spec()
            .enabled(context, true),
        |el| {
            el.on_action(
                cx.listener(|this, _: &actions::PythonInterpreterMenu, window, cx| {
                    let viewport = window.viewport_size();
                    this.toggle_python_interpreter_menu(
                        Rect {
                            x: (viewport.width / 2.).into(),
                            y: viewport.height.into(),
                            width: 0.,
                            height: 0.,
                        },
                        cx,
                    );
                }),
            )
        },
    )
}

impl Foundation {
    pub(crate) fn python_status_label(&self) -> Option<String> {
        self.project_root.as_ref()?;
        let model = &self.python.model;
        if !model.has_project_environment()
            && self.python_debug_hint().is_none()
            && !self
                .documents
                .active()
                .is_some_and(|doc| is_python(&doc.path))
        {
            return None;
        }
        let mut text = model
            .current()
            .map_or_else(|| "Python · no interpreter".into(), label);
        if let Some(suffix) = self.python_server_suffix() {
            text.push_str(" · ");
            text.push_str(suffix);
        }
        Some(text)
    }

    pub(crate) fn python_status(&self, a: &ThemeAdapter) -> Option<Stateful<Div>> {
        let text = self.python_status_label()?;
        let bounds = self.python.widget.bounds.clone();
        Some(
            div()
                .id("python-interpreter-status")
                .debug_selector(|| "python-interpreter-status".into())
                .relative()
                .flex_shrink_0()
                .cursor_pointer()
                .hover(|el| el.text_color(color(a.theme.color.text_primary)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(|_, window, cx| {
                    window.dispatch_action(Box::new(actions::PythonInterpreterMenu), cx)
                })
                .child(text)
                .child(
                    canvas(
                        move |rect, _, _| {
                            bounds.set(Rect {
                                x: rect.origin.x.into(),
                                y: rect.origin.y.into(),
                                width: rect.size.width.into(),
                                height: rect.size.height.into(),
                            })
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .top(length(a.scales.space.step_0))
                    .left(length(a.scales.space.step_0))
                    .size_full(),
                ),
        )
    }

    pub(crate) fn python_interpreter_menu_visible(&self) -> bool {
        self.menu.is_some() && self.python.widget.generation == Some(self.menu_generation)
    }

    pub(crate) fn toggle_python_interpreter_menu(
        &mut self,
        fallback: Rect,
        cx: &mut Context<Self>,
    ) {
        if !ActionId::PythonInterpreterMenu
            .spec()
            .enabled(&self.action_context(), true)
        {
            return;
        }
        if self.python_interpreter_menu_visible() {
            self.dismiss_menu(cx);
            return;
        }
        self.commit_composition();
        self.sync_python_interpreters(true, cx);
        let anchor = self.python.widget.bounds.get();
        let (rows, commands) = self.python_menu_rows();
        self.open_choice_menu(rows, if anchor.width > 0. { anchor } else { fallback }, cx);
        self.python.widget.generation = Some(self.menu_generation);
        self.python.widget.commands = commands;
    }

    pub(crate) fn refresh_python_interpreter_menu(&mut self, cx: &mut Context<Self>) {
        if !self.python_interpreter_menu_visible() {
            return;
        }
        let (rows, commands) = self.python_menu_rows();
        let menu = self.menu.as_mut().unwrap();
        let highlighted = menu.state.levels[0]
            .highlighted
            .and_then(|index| menu.state.levels[0].rows.get(index))
            .and_then(|previous| {
                rows.iter()
                    .position(|row| row.enabled && row.title() == previous.title())
            });
        menu.state = MenuState::new(rows);
        menu.state.levels[0].highlighted = highlighted;
        self.python.widget.commands = commands;
        cx.notify();
    }

    fn python_menu_rows(&self) -> (Vec<Row>, Vec<Command>) {
        let mut rows = Vec::new();
        let mut commands = Vec::new();
        let Some(root) = self.project_root.as_deref() else {
            return (rows, commands);
        };
        for entry in &self.python.model.entries {
            let Some(path) = entry.path.as_deref() else {
                continue;
            };
            let mut text = format!(
                "{} · {}",
                label(entry),
                project_relative(root, path).display()
            );
            let needs_trust = self.python_trust() != Some(true) && requires_trust(root, entry);
            if let Some(unavailable) = &entry.unavailable {
                text.push_str(&format!(" · {}", unavailable.reason));
            } else if needs_trust {
                text.push_str(" · needs trust");
            }
            let mut row = Row::choice(text, commands.len());
            row.enabled = !needs_trust && entry.selectable().is_some();
            row.checked = self.python.model.selected.as_deref() == Some(path);
            rows.push(row);
            commands.push(Command::Select(path.to_owned()));
        }
        let server_hint = self.python_server_hint();
        if rows.is_empty() && self.python.model.hints().next().is_none() {
            rows.push(info("No Python interpreter found".into()));
        }
        if let Some(detail) = self.python_server_detail() {
            rows.extend([Row::separator(), info(detail.into())]);
        }
        if let Some(detail) = self.ruff_server_detail() {
            rows.extend([Row::separator(), info(detail.into())]);
        }
        for hint in self
            .python
            .model
            .hints()
            .chain(server_hint)
            .chain(self.ruff_server_hint())
            .chain(self.pytest_hint())
            .chain(self.python_debug_hint())
        {
            rows.extend([
                Row::separator(),
                info(hint.reason),
                info(hint.command.clone()),
                Row::choice("Copy".into(), commands.len()),
            ]);
            commands.push(Command::Copy(hint.command));
        }
        let mut restart = Row::choice("Restart Python Language Servers".into(), commands.len());
        restart.enabled = self.python_servers_restartable();
        rows.extend([
            Row::separator(),
            restart,
            Row::action(ActionId::PythonSettings, &self.action_context(), true),
        ]);
        commands.push(Command::RestartServers);
        (rows, commands)
    }

    pub(crate) fn pick_python_interpreter_menu(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(command) = self.python.widget.commands.get(index).cloned() else {
            return;
        };
        self.clear_menu(cx);
        match command {
            Command::Select(path) => {
                if self.can_select_python_interpreter(&path) {
                    self.select_python_interpreter(&path, cx);
                }
            }
            Command::Copy(command) => {
                crate::clipboard_history::write(ClipboardItem::new_string(command), cx);
            }
            Command::RestartServers => {
                if self.python_servers_restartable() {
                    self.commit_composition();
                    for kind in PYTHON_SERVERS {
                        self.retire_web_language_server(kind, cx);
                    }
                }
            }
        }
    }

    fn python_servers_restartable(&self) -> bool {
        self.web_servers_restartable()
            && PYTHON_SERVERS
                .iter()
                .any(|&kind| self.web_ready_session(kind).is_some())
    }

    pub(crate) fn can_select_python_interpreter(&self, path: &Path) -> bool {
        self.project_root.as_deref().is_some_and(|root| {
            self.python.model.entries.iter().any(|entry| {
                entry.selectable() == Some(path)
                    && (self.python_trust() == Some(true) || !requires_trust(root, entry))
            })
        })
    }
}

fn info(label: String) -> Row {
    let mut row = Row::choice(label, 0);
    row.enabled = false;
    row
}

#[cfg(test)]
mod tests {
    use super::Command;
    use gpui::TestAppContext;

    #[gpui::test]
    fn missing_basedpyright_without_an_interpreter_has_a_status_copy(cx: &mut TestAppContext) {
        let fixture = crate::run_tests::Fixture::new(cx, true);
        fixture.view(cx).update(cx, |view, _| {
            view.python.model = Default::default();
            view.web_lsp.scene_status = Some((
                tempest_lsp::web::ServerKind::Python,
                tempest_lsp::lifecycle::State::NotFound(tempest_lsp::python::MISSING.into()),
            ));
            let (rows, commands) = view.python_menu_rows();
            assert!(rows.iter().any(|row| row.title() == "Copy"));
            assert!(commands.iter().any(|command| {
                matches!(command, Command::Copy(text) if text == "pipx install basedpyright")
            }));
        });
    }

    #[gpui::test]
    fn a_uv_project_without_an_interpreter_copies_the_uv_command_in_status(
        cx: &mut TestAppContext,
    ) {
        let fixture = crate::run_tests::Fixture::new(cx, true);
        std::fs::write(fixture.project.join("uv.lock"), "").unwrap();
        fixture.view(cx).update(cx, |view, _| {
            view.python.model = Default::default();
            view.web_lsp.scene_status = Some((
                tempest_lsp::web::ServerKind::Python,
                tempest_lsp::lifecycle::State::NotFound(tempest_lsp::python::MISSING.into()),
            ));
            let (rows, commands) = view.python_menu_rows();
            assert!(rows.iter().any(|row| row.title() == "Copy"));
            let copy = commands.iter().find_map(|command| match command {
                Command::Copy(text) if text.ends_with(" basedpyright") => Some(text.as_str()),
                _ => None,
            });
            assert_eq!(copy, Some("uv add --dev basedpyright"));
        });
    }
}

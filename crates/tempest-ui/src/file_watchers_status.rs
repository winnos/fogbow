//! Status and actions for File Watchers that need attention.
use std::{cell::Cell, collections::BTreeSet, path::Path, rc::Rc};

use gpui::{prelude::*, *};
use tempest_watchers::Failure;

use crate::{
    actions,
    foundation::Foundation,
    state::{
        actions::{ActionContext, ActionId},
        dock::ToolWindowId,
        label::single_line,
        menu::Row,
        runs::Identity,
        tooltip::Rect,
    },
    theme_adapter::{ThemeAdapter, color, length},
};

#[derive(Default)]
pub(crate) struct Widget {
    bounds: Rc<Cell<Rect>>,
    generation: Option<usize>,
    commands: Vec<Command>,
}

#[derive(Clone)]
enum Command {
    ShowOutput(String),
    Reenable(String),
}

pub(crate) fn register(
    el: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    el.when(
        ActionId::FileWatchersStatusMenu
            .spec()
            .enabled(context, true),
        |el| {
            el.on_action(
                cx.listener(|this, _: &actions::FileWatchersStatusMenu, _, cx| {
                    this.toggle_watcher_status_menu(cx);
                }),
            )
        },
    )
}

impl Foundation {
    pub(crate) fn watcher_folder_trusted(&self) -> bool {
        self.server_trust() == Some(true) && !self.file_watchers.state.refused
    }

    fn watchers_paused(&self) -> bool {
        self.power_save()
            && self.watcher_folder_trusted()
            && self
                .file_watchers
                .state
                .rules
                .iter()
                .any(|rule| rule.enabled)
    }

    pub(crate) fn has_watcher_status(&self) -> bool {
        let state = &self.file_watchers.state;
        !state.failed.is_empty()
            || !state.disabled.is_empty()
            || state.config_error.is_some()
            || self.watchers_paused()
    }

    pub(crate) fn watcher_status_label(&self) -> Option<String> {
        if !self.has_watcher_status() {
            return None;
        }
        let state = &self.file_watchers.state;
        let mut label = String::from("File Watchers");
        if !state.failed.is_empty() {
            label.push_str(&format!(" · {} failed", state.failed.len()));
        }
        if !state.disabled.is_empty() {
            label.push_str(&format!(" · {} disabled", state.disabled.len()));
        }
        if state.config_error.is_some() {
            label.push_str(" · config error");
        }
        if self.watchers_paused() {
            label.push_str(" · paused");
        }
        Some(label)
    }

    pub(crate) fn watcher_status(&self, a: &ThemeAdapter) -> Option<Stateful<Div>> {
        let label = self.watcher_status_label()?;
        let bounds = self.file_watchers.status_widget.bounds.clone();
        Some(
            div()
                .id("file-watchers-status")
                .debug_selector(|| "file-watchers-status".into())
                .relative()
                .flex_shrink_0()
                .text_color(color(a.theme.color.diag_warning))
                .hover(|el| el.text_color(color(a.theme.color.text_primary)))
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(|_, window, cx| {
                    window.dispatch_action(Box::new(actions::FileWatchersStatusMenu), cx);
                })
                .child(label)
                .child(
                    canvas(
                        move |rect, _, _| {
                            bounds.set(Rect {
                                x: rect.origin.x.into(),
                                y: rect.origin.y.into(),
                                width: rect.size.width.into(),
                                height: rect.size.height.into(),
                            });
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

    pub(crate) fn watcher_status_menu_visible(&self) -> bool {
        self.menu.is_some()
            && self.file_watchers.status_widget.generation == Some(self.menu_generation)
    }

    pub(crate) fn toggle_watcher_status_menu(&mut self, cx: &mut Context<Self>) {
        let context = self.action_context();
        let anchor = self.file_watchers.status_widget.bounds.get();
        if anchor.width <= 0.
            || !ActionId::FileWatchersStatusMenu
                .spec()
                .enabled(&context, true)
        {
            return;
        }
        if self.watcher_status_menu_visible() {
            self.dismiss_menu(cx);
            return;
        }
        self.commit_composition();
        let state = &self.file_watchers.state;
        let root = self
            .canonical_file_operation_root
            .as_deref()
            .unwrap_or_else(|| Path::new(""));
        let names: BTreeSet<_> = state.failed.keys().chain(state.disabled.keys()).collect();
        let mut rows = Vec::new();
        let mut commands = Vec::new();
        for name in names {
            if !rows.is_empty() {
                rows.push(Row::separator());
            }
            let disabled = state.disabled.get(name);
            let reason = disabled.map_or_else(
                || state.failed[name].clone(),
                |failure| failure_message(failure, root),
            );
            rows.push(info(format!(
                "{} · {}",
                single_line(name),
                single_line(&reason)
            )));
            let mut output = Row::choice("Show output".into(), commands.len());
            output.enabled = self.watcher_run(name).is_some();
            rows.push(output);
            commands.push(Command::ShowOutput(name.to_owned()));
            if disabled.is_some() {
                let mut enable = Row::choice("Re-enable".into(), commands.len());
                enable.enabled = self.watcher_folder_trusted();
                rows.push(enable);
                commands.push(Command::Reenable(name.to_owned()));
            }
        }
        if let Some(error) = &state.config_error {
            rows.push(info(single_line(error)));
        }
        if self.watchers_paused() {
            rows.push(info("Paused by Power Save Mode".into()));
        }
        rows.push(Row::separator());
        rows.push(Row::action(ActionId::FileWatchersSettings, &context, true));
        self.open_choice_menu(rows, anchor, cx);
        self.file_watchers.status_widget.generation = Some(self.menu_generation);
        self.file_watchers.status_widget.commands = commands;
    }

    pub(crate) fn pick_watcher_status_menu(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(command) = self
            .file_watchers
            .status_widget
            .commands
            .get(index)
            .cloned()
        else {
            return;
        };
        self.clear_menu(cx);
        match command {
            Command::ShowOutput(rule) => {
                if let Some(id) = self.watcher_run(&rule) {
                    self.runs.model.activate(id);
                    self.show_tool_window(ToolWindowId::Run, window, cx);
                }
            }
            Command::Reenable(rule) => self.reenable_watcher_rule(&rule, cx),
        }
    }

    fn watcher_run(&self, rule: &str) -> Option<crate::state::runs::RunId> {
        self.runs.model.entries().iter().find_map(|run| {
            matches!(&run.identity, Identity::Watcher(name) if name == rule).then_some(run.id)
        })
    }
}

fn info(label: String) -> Row {
    let mut row = Row::choice(label, 0);
    row.enabled = false;
    row
}

pub(crate) fn failure_message(failure: &Failure, root: &Path) -> String {
    match failure {
        Failure::ProgramNotFound => "Program not found".into(),
        Failure::Spawn(reason) => format!("Could not start program: {reason}"),
        Failure::BadCwd(path) => {
            let relative = path
                .strip_prefix(root)
                .ok()
                .or_else(|| path.file_name().map(Path::new))
                .filter(|path| !path.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."));
            format!("Invalid working directory: {}", relative.display())
        }
        Failure::UnresolvedMacro(name) => format!("Unresolved macro {name}"),
    }
}

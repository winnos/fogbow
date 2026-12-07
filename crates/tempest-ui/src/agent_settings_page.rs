//! Settings controls and executable status for Agent Chat.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

use gpui::{prelude::*, *};
use tempest_agent::discovery::{self, Located};

use crate::{
    clipboard_history,
    foundation::Foundation,
    popup::{QueryPaint, paint_query},
    settings_dialog::{page_heading, settings_button},
    state::{
        agent_chat::settings::{AgentChoice, Control, Draft, Field, LaunchSettings, Mode},
        measurement::Target,
        settings_dialog::Page,
        settings_write::edit_agent_settings,
    },
    theme_adapter::{ThemeAdapter, color, length},
    typescript::SettingWrite,
};

#[derive(PartialEq, Eq)]
struct Scope {
    root: PathBuf,
    directory: PathBuf,
    injected: Option<OsString>,
    commands: [LaunchSettings; 4],
}

pub(crate) struct AgentSettingsDiscovery {
    scope: Scope,
    results: Option<[Located; 4]>,
    _task: Task<()>,
}

pub(crate) fn display_path(path: &Path) -> String {
    if let Some(home) = std::env::home_dir()
        && let Ok(relative) = path.strip_prefix(home)
    {
        return Path::new("~").join(relative).display().to_string();
    }
    path.display().to_string()
}

fn labelled_control(a: &ThemeAdapter, label: &'static str, control: impl IntoElement) -> Div {
    let s = &a.scales;
    div()
        .flex()
        .items_center()
        .gap(length(s.space.step_2))
        .child(
            div()
                .w(length(s.metric.settings_postfix_key_width))
                .flex_shrink_0()
                .child(label),
        )
        .child(div().flex_1().min_w(length(s.space.step_0)).child(control))
}

impl Foundation {
    pub(crate) fn load_agent_settings(&mut self) {
        let dialog = self.settings_dialog.as_mut().unwrap();
        if dialog.agents.is_none() {
            dialog.agents = Some(Draft::new(&self.settings));
            self.agent_settings_scroll = ScrollHandle::new();
        }
    }

    fn agent_settings_draft(&self) -> &Draft {
        self.settings_dialog
            .as_ref()
            .unwrap()
            .agents
            .as_ref()
            .unwrap()
    }

    fn agent_settings_draft_mut(&mut self) -> &mut Draft {
        self.settings_dialog
            .as_mut()
            .unwrap()
            .agents
            .as_mut()
            .unwrap()
    }

    pub(crate) fn sync_agent_settings_discovery(&mut self, cx: &mut Context<Self>) {
        let Some((root, directory, injected)) = self.agent_discovery_scope().filter(|_| {
            self.settings_dialog
                .as_ref()
                .is_some_and(|dialog| dialog.page == Page::Agents)
        }) else {
            self.agent_settings_discovery = None;
            return;
        };
        let scope = Scope {
            root: root.to_owned(),
            directory: directory.to_owned(),
            injected: injected.map(Into::into),
            commands: AgentChoice::ALL
                .map(|agent| LaunchSettings::for_agent(&self.settings, agent.preset().id)),
        };
        if self
            .agent_settings_discovery
            .as_ref()
            .is_some_and(|current| current.scope == scope)
        {
            return;
        }
        let lookup =
            crate::run_environment::path(scope.injected.as_ref(), &mut self.runs.path_probe, cx);
        let Scope {
            root,
            directory,
            commands,
            ..
        } = &scope;
        let (root, directory, commands) = (root.clone(), directory.clone(), commands.clone());
        let resolve = cx.background_spawn(async move {
            let path = lookup.await.path;
            commands.map(|launch| {
                discovery::locate_on_absolute_path(
                    launch.preset,
                    Some(Path::new(&launch.command)),
                    &root,
                    &path,
                    &directory,
                )
            })
        });
        let task = cx.spawn(async move |view, cx| {
            let results = resolve.await;
            let _ = view.update(cx, |view, cx| {
                if let Some(current) = &mut view.agent_settings_discovery {
                    current.results = Some(results);
                    cx.notify();
                }
            });
        });
        self.agent_settings_discovery = Some(AgentSettingsDiscovery {
            scope,
            results: None,
            _task: task,
        });
    }

    pub(crate) fn agent_settings_display_path(&self, path: &Path) -> String {
        if self.run_environment.is_some()
            && let Some(relative) = [
                self.project_root.as_deref(),
                self.canonical_file_operation_root.as_deref(),
                self.config_directory.as_deref(),
            ]
            .into_iter()
            .flatten()
            .find_map(|root| path.strip_prefix(root).ok())
        {
            return relative.display().to_string();
        }
        display_path(path)
    }

    fn agent_settings_focus_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.line_bounds = None;
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    pub(crate) fn agent_settings_key(
        &mut self,
        key: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = self.agent_settings_draft_mut();
        match key.key.as_str() {
            "tab" => {
                let index = draft
                    .focus
                    .and_then(|focus| Control::ORDER.iter().position(|&item| item == focus));
                let next = if key.modifiers.shift {
                    index.map_or(Some(Control::ORDER.len() - 1), |i| i.checked_sub(1))
                } else {
                    Some(index.map_or(0, |i| i + 1))
                };
                draft.focus = next.and_then(|i| Control::ORDER.get(i)).copied();
                draft.scroll.set(0.);
                if let Some(index) = next.filter(|&index| index < Control::ORDER.len()) {
                    self.agent_settings_scroll
                        .scroll_to_item(CONTROL_ROWS[index]);
                }
                self.agent_settings_focus_changed(window, cx);
            }
            "left" | "right" | "up" | "down" => {
                let previous = matches!(key.key.as_str(), "left" | "up");
                match draft.focus {
                    Some(Control::DefaultAgent) => {
                        let agents = AgentChoice::ALL;
                        let index = agents
                            .iter()
                            .position(|&agent| agent == draft.default)
                            .unwrap();
                        draft.default = agents[if previous {
                            index.saturating_sub(1)
                        } else {
                            (index + 1).min(agents.len() - 1)
                        }];
                    }
                    Some(Control::Permission(index)) => {
                        draft.modes[index] = if previous {
                            Mode::Ask
                        } else {
                            Mode::FullAccess
                        };
                    }
                    _ => {}
                }
                cx.notify();
            }
            "enter" => self.apply_agent_settings_page(window, cx),
            _ => {}
        }
    }

    fn apply_agent_settings_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_composition();
        let changes = self.agent_settings_draft().changes();
        let result = if changes.is_empty() {
            Ok(())
        } else {
            self.write_setting(
                |source| edit_agent_settings(source, &changes),
                SettingWrite::Setting("agent settings"),
                cx,
            )
        };
        match result {
            Ok(()) => {
                let mut saved = Draft::new(&self.settings);
                let draft = self.agent_settings_draft_mut();
                saved.focus = draft.focus;
                *draft = saved;
            }
            Err((summary, detail)) => {
                self.agent_settings_draft_mut().error = Some(format!("{summary}. {detail}"));
            }
        }
        self.agent_settings_focus_changed(window, cx);
    }

    pub(crate) fn agent_settings_page(&self, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let draft = self.agent_settings_draft();
        let s = &a.scales;
        let c = &a.theme.color;
        let defaults = AgentChoice::ALL.into_iter().zip([
            "settings-agents-default-claude",
            "settings-agents-default-gemini",
            "settings-agents-default-codex",
            "settings-agents-default-custom",
        ]);
        let mut page = div()
            .id("settings-agents-page")
            .debug_selector(|| "settings-agents-page".into())
            .size_full()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .track_scroll(&self.agent_settings_scroll)
            .gap(length(s.space.step_2))
            .child(page_heading("Agents", a))
            .child(labelled_control(
                a,
                "Default agent",
                div()
                    .flex()
                    .flex_wrap()
                    .gap(length(s.space.step_1))
                    .children(defaults.map(|(agent, id)| {
                        settings_button(
                            id,
                            agent.preset().name,
                            true,
                            a,
                            cx,
                            move |this, window, cx| {
                                this.commit_composition();
                                let draft = this.agent_settings_draft_mut();
                                draft.default = agent;
                                draft.focus = Some(Control::DefaultAgent);
                                this.agent_settings_focus_changed(window, cx);
                            },
                        )
                        .when(draft.default == agent, |el| {
                            el.bg(color(c.fill_selected))
                                .when(draft.focus == Some(Control::DefaultAgent), |el| {
                                    el.border_color(color(c.focus_ring))
                                })
                        })
                    })),
            ));
        for (index, (agent, field)) in AgentChoice::ALL.into_iter().zip(Field::ALL).enumerate() {
            let custom = agent == AgentChoice::Custom;
            page = page
                .child(self.agent_settings_status(index, agent, a, cx))
                .child(labelled_control(
                    a,
                    if custom { "Command" } else { "Executable path" },
                    self.agent_settings_field(field, a, cx),
                ))
                .when(custom, |el| {
                    el.child(labelled_control(
                        a,
                        "Arguments",
                        self.agent_settings_field(Field::CustomArguments, a, cx),
                    ))
                })
                .child(labelled_control(
                    a,
                    "Permissions",
                    self.agent_settings_permission(index, a, cx),
                ));
        }
        page.child(div().flex().child(settings_button(
            "settings-agents-apply",
            "Apply",
            self.config_directory.is_some(),
            a,
            cx,
            Self::apply_agent_settings_page,
        )))
        .when_some(draft.error.as_ref(), |el, error| {
            el.child(
                div()
                    .debug_selector(|| "settings-agents-error".into())
                    .text_color(color(c.diag_error))
                    .child(error.clone()),
            )
        })
        .into_any_element()
    }

    fn agent_settings_permission(&self, index: usize, a: &ThemeAdapter, cx: &Context<Self>) -> Div {
        let draft = self.agent_settings_draft();
        let c = &a.theme.color;
        let ids = [
            [
                "settings-agents-claude-ask",
                "settings-agents-claude-full-access",
            ],
            [
                "settings-agents-gemini-ask",
                "settings-agents-gemini-full-access",
            ],
            [
                "settings-agents-codex-ask",
                "settings-agents-codex-full-access",
            ],
            [
                "settings-agents-custom-ask",
                "settings-agents-custom-full-access",
            ],
        ];
        div()
            .flex()
            .flex_wrap()
            .gap(length(a.scales.space.step_1))
            .children(
                [(Mode::Ask, "Ask"), (Mode::FullAccess, "Full access")]
                    .into_iter()
                    .zip(ids[index])
                    .map(|((mode, name), id)| {
                        settings_button(id, name, true, a, cx, move |this, window, cx| {
                            this.commit_composition();
                            let draft = this.agent_settings_draft_mut();
                            draft.modes[index] = mode;
                            draft.focus = Some(Control::Permission(index));
                            this.agent_settings_focus_changed(window, cx);
                        })
                        .when(draft.modes[index] == mode, |el| {
                            el.bg(color(c.fill_selected))
                                .when(draft.focus == Some(Control::Permission(index)), |el| {
                                    el.border_color(color(c.focus_ring))
                                })
                        })
                    }),
            )
    }

    pub(crate) fn agent_settings_location(&self, index: usize) -> Option<&Located> {
        self.agent_settings_discovery
            .as_ref()?
            .results
            .as_ref()?
            .get(index)
    }

    fn agent_settings_status(
        &self,
        index: usize,
        agent: AgentChoice,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Div {
        let s = &a.scales;
        let c = &a.theme.color;
        let (detail, hint) = match self.agent_settings_location(index) {
            Some(Located::Executable(path)) => (
                format!("Found · {}", self.agent_settings_display_path(path)),
                None,
            ),
            Some(Located::NotInstalled(Some(hint))) => ("Not installed".into(), Some(*hint)),
            Some(Located::NotInstalled(None)) => ("Set an executable command".into(), None),
            Some(Located::NeedsTrustedProject) => ("Open a trusted project to check".into(), None),
            None if self.agent_settings_discovery.is_some() => ("Checking…".into(), None),
            None => ("Open a trusted project to check".into(), None),
        };
        let heading = agent.preset().name;
        let mut status = div()
            .debug_selector(move || format!("settings-agents-{}-status", agent.setting_value()))
            .mt(length(s.space.step_2))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(length(s.space.step_2))
            .text_color(color(c.text_secondary))
            .child(
                page_heading(heading, a)
                    .debug_selector(move || format!("settings-agents-heading:{heading}"))
                    .text_color(color(c.text_primary)),
            )
            .child(detail);
        if let Some(hint) = hint {
            let ids = [
                "settings-agents-claude-copy",
                "settings-agents-gemini-copy",
                "settings-agents-codex-copy",
                "settings-agents-custom-copy",
            ];
            status = status
                .child(
                    div()
                        .font_family(a.code_family())
                        .text_size(length(s.typography.code_sm.size))
                        .px(length(s.space.step_1))
                        .rounded(length(s.radius.sm))
                        .bg(color(c.surface_chrome))
                        .child(hint.command),
                )
                .child(settings_button(
                    ids[index],
                    "Copy",
                    true,
                    a,
                    cx,
                    move |this, window, cx| {
                        this.commit_composition();
                        window.notify_text_input_changed(&this.focus_handle);
                        clipboard_history::write(
                            ClipboardItem::new_string(hint.command.into()),
                            cx,
                        );
                        cx.notify();
                    },
                ))
                .children(hint.note);
        }
        status
    }

    fn agent_settings_field(
        &self,
        field: Field,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let id = field.key();
        let s = &a.scales;
        let c = &a.theme.color;
        let draft = self.agent_settings_draft();
        let control = Control::Text(field);
        let active = draft.focus == Some(control);
        let owner = cx.entity();
        let placeholder = match field {
            Field::CustomCommand => "Command or path",
            Field::CustomArguments => "",
            _ => "Automatic discovery",
        };
        div()
            .id(id)
            .debug_selector(move || id.into())
            .w_full()
            .h(length(s.metric.button_height))
            .rounded(length(s.radius.sm))
            .border(length(s.border.hairline))
            .border_color(color(if active {
                c.focus_ring
            } else {
                c.border_subtle
            }))
            .bg(color(c.surface_editor))
            .cursor(CursorStyle::IBeam)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    let index = if this.agent_settings_draft().focus == Some(control) {
                        this.character_index_for_point(event.position, window, cx)
                    } else {
                        None
                    };
                    this.commit_composition();
                    let draft = this.agent_settings_draft_mut();
                    draft.focus = Some(control);
                    if let Some(index) = index {
                        let input = draft.focused_input_mut().unwrap();
                        let byte = input.buffer.utf16_offset_to_byte(index);
                        input.select_pointer(byte, event.modifiers.shift, event.click_count);
                    } else {
                        draft.scroll.set(0.);
                    }
                    this.agent_settings_focus_changed(window, cx);
                    cx.stop_propagation();
                }),
            )
            .when(!active, |el| {
                let text = draft.input(field).text();
                let text = if field == Field::CustomArguments {
                    text
                } else {
                    self.agent_settings_display_path(Path::new(&text))
                };
                el.px(length(s.space.step_2))
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .child(
                        div()
                            .min_w(length(s.space.step_0))
                            .text_ellipsis()
                            .when(text.is_empty(), |el| el.text_color(color(c.text_muted)))
                            .child(if text.is_empty() {
                                placeholder.into()
                            } else {
                                text
                            }),
                    )
            })
            .when(active, |el| {
                el.child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, window, cx| {
                            let (focus, bounds) = owner.update(cx, |view, cx| {
                                let draft = view.agent_settings_draft();
                                let input = draft.input(field);
                                let bounds = paint_query(
                                    view,
                                    QueryPaint {
                                        input,
                                        placeholder,
                                        scroll: &draft.scroll,
                                        target: Target::LineInput {
                                            session: view.popup_generation,
                                            revision: input.revision,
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
            })
    }
}

// Direct children of the scrollable form, including headings and status rows.
const CONTROL_ROWS: [usize; 10] = [1, 3, 4, 6, 7, 9, 10, 12, 13, 14];

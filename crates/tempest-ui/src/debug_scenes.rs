use std::{path::Path, sync::Arc};

use gpui::{Context, EntityInputHandler, Window};
use tempest_dap::{
    Inspector, InspectorPort, InspectorProcess, OutputCategory, SessionEvent, SessionId,
    protocol::{
        Breakpoint, Capabilities, CompletionItem, EvaluateResult, Scope, Source, StackFrame,
        Thread, Variable,
    },
};
use tempest_text::SelectionSet;

use crate::{
    attach_picker::process_rows,
    debug::{Payload, Update},
    debug_panel::DebugTab,
    foundation::Foundation,
    state::{
        actions::ActionId,
        debug::{
            ConsoleInputState, DebugCommand, DebugReply, LaunchKind, LaunchRequest, Phase, Ticket,
        },
        debug_console::RowView,
        diagnostics::{Diagnostic, Severity},
        dock::ToolWindowId,
        git_markers::{ChangeKind, Marker},
        line_input::LineInput,
        scenes::DebugScene,
        terminal::Emulator,
    },
    terminal::Session,
};

impl Foundation {
    pub fn arrange_debug_scene(
        &mut self,
        kind: DebugScene,
        root: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match kind {
            DebugScene::GutterBreakpoints => self.arrange_gutter_breakpoints(root, window, cx),
            DebugScene::WindowPaused
            | DebugScene::Console
            | DebugScene::WindowEmpty
            | DebugScene::PausedLine
            | DebugScene::Variables
            | DebugScene::Watches
            | DebugScene::WatchTelex
            | DebugScene::Evaluate
            | DebugScene::EvaluateTelex
            | DebugScene::QuickEvaluate
            | DebugScene::HoverValue
            | DebugScene::TestPaused
            | DebugScene::ConsoleRepl
            | DebugScene::ConsoleMultiline
            | DebugScene::ConsoleTelex
            | DebugScene::ConsoleCompletion
            | DebugScene::ConsoleRunning
            | DebugScene::AttachPicker
            | DebugScene::AttachPickerTelex
            | DebugScene::AttachPickerEmpty
            | DebugScene::Attached => {
                self.arrange_debug_window(kind, root, window, cx);
            }
        }
    }

    fn arrange_gutter_breakpoints(
        &mut self,
        root: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.project_root.as_deref() != Some(root) {
            self.open_project(root.to_owned(), cx);
            window.set_window_title(&crate::project_switch::window_title(root));
        }
        let path = root.join("server.js");
        let Some(doc) = self.documents.active().filter(|doc| doc.path == path) else {
            self.open_document(path, cx);
            return;
        };
        if doc.buffer.is_none() || !self.active_syntax_ready() {
            return;
        }
        let id = doc.id;
        self.focus_editor(window, cx);
        self.select_at(0, false, false, cx);
        self.editor_command(ActionId::Fold, window, cx);
        self.git.marker_root = Some(root.to_owned());
        let doc = self
            .documents
            .get_mut(id)
            .expect("breakpoint scene document");
        if doc.breakpoints.at(0).is_none() {
            doc.breakpoints.toggle(0);
        }
        if doc.breakpoints.at(5).is_none() {
            doc.breakpoints.toggle(5);
            doc.breakpoints.toggle_enabled(5);
        }
        doc.changes.publish(
            doc.changes.generation,
            vec![Marker {
                rows: 0..1,
                kind: ChangeKind::Modified,
                staged: false,
            }],
        );
        doc.diagnostics.entries = Arc::new(vec![Diagnostic {
            server: tempest_lsp::lifecycle::ServerId(0),
            range: 9..18,
            severity: Severity::Warning,
            unnecessary: false,
            deprecated: false,
            source: None,
            code: None,
            message: "Check the server configuration.".into(),
        }]);
        doc.diagnostics.revision += 1;
        cx.notify();
    }

    fn arrange_debug_window(
        &mut self,
        kind: DebugScene,
        root: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.project_root.as_deref() != Some(root) {
            self.open_project(root.to_owned(), cx);
            window.set_window_title(&crate::project_switch::window_title(root));
        }
        let test_paused = kind == DebugScene::TestPaused;
        let filename = if test_paused {
            crate::test_scenes::DEBUG_TEST_FILE
        } else {
            "server.js"
        };
        let path = root.join(filename);
        let Some(doc) = self.documents.active().filter(|doc| doc.path == path) else {
            self.open_document(path, cx);
            return;
        };
        if doc.buffer.is_none() || !self.active_syntax_ready() {
            return;
        }
        if matches!(
            kind,
            DebugScene::AttachPicker
                | DebugScene::AttachPickerTelex
                | DebugScene::AttachPickerEmpty
        ) {
            self.arrange_attach_picker_scene(kind, root, window, cx);
            return;
        }
        let paused_line = kind == DebugScene::PausedLine;
        if test_paused && doc.breakpoints.at(2).is_none() {
            self.toggle_breakpoint_at(2, cx);
        }
        if paused_line {
            self.focus_editor(window, cx);
            for row in [1, 2] {
                if self
                    .documents
                    .active()
                    .unwrap()
                    .breakpoints
                    .at(row)
                    .is_none()
                {
                    self.toggle_breakpoint_at(row, cx);
                }
            }
        } else if !self.dock.showing(ToolWindowId::Debug) {
            self.toggle_tool_window(ToolWindowId::Debug, window, cx);
        }
        let console = matches!(
            kind,
            DebugScene::Console
                | DebugScene::ConsoleRepl
                | DebugScene::ConsoleMultiline
                | DebugScene::ConsoleTelex
                | DebugScene::ConsoleCompletion
                | DebugScene::ConsoleRunning
        );
        self.debug.tab = if console {
            DebugTab::Console
        } else {
            DebugTab::Debugger
        };
        if kind != DebugScene::WindowEmpty && !self.debug.controller.live() {
            let (name, target) = match kind {
                DebugScene::Attached => (
                    "Attach 127.0.0.1:9229",
                    LaunchKind::Attach {
                        host: "127.0.0.1".into(),
                        port: 9229,
                    },
                ),
                DebugScene::TestPaused => {
                    ("rounds fractional tax", LaunchKind::Program(path.clone()))
                }
                _ => ("Development server", LaunchKind::Program(path.clone())),
            };
            self.debug.controller.launch(LaunchRequest {
                name: name.into(),
                root: root.to_owned(),
                target,
                args: Vec::new(),
                cwd: root.to_owned(),
                breakpoints: self.breakpoint_requests(),
                exception_filters: Vec::new(),
            });
            let launch = self.debug.controller.launch_id();
            let paused_session = if test_paused {
                let child = SessionId(1);
                self.update_debug(
                    Update {
                        launch,
                        payload: Payload::Event(SessionEvent::ChildStarted {
                            session: child,
                            parent: SessionId::ROOT,
                            name: "Jest".into(),
                        }),
                    },
                    cx,
                );
                child
            } else {
                SessionId::ROOT
            };
            let running_console = kind == DebugScene::ConsoleRunning;
            let thread_state = if running_console {
                SessionEvent::Thread {
                    session: SessionId::ROOT,
                    thread_id: 1,
                    started: true,
                }
            } else {
                SessionEvent::Stopped {
                    session: paused_session,
                    thread_id: Some(1),
                    reason: "breakpoint".into(),
                    description: None,
                    hit_breakpoint_ids: Vec::new(),
                    all_threads_stopped: true,
                }
            };
            for payload in [
                Payload::Reply(DebugReply::Started),
                Payload::Event(SessionEvent::Output {
                    session: SessionId::ROOT,
                    category: OutputCategory::Stdout,
                    text: if test_paused {
                        "Jest: rounds fractional tax\n"
                    } else {
                        "Listening on :3000\nGET /health 200\n"
                    }
                    .into(),
                    source: None,
                    line: None,
                    variables_reference: 0,
                }),
                Payload::Event(thread_state),
            ] {
                self.update_debug(Update { launch, payload }, cx);
            }
            if running_console {
                self.arrange_console_content(kind, window, cx);
                return;
            }
            if paused_line || test_paused {
                let locations: &[(u32, bool)] = if test_paused {
                    &[(3, true)]
                } else {
                    &[(2, false), (3, true)]
                };
                let breakpoints = locations
                    .iter()
                    .map(|&(line, verified)| Breakpoint {
                        id: Some(i64::from(line)),
                        verified,
                        message: None,
                        source: None,
                        line: Some(line),
                    })
                    .collect();
                self.update_debug(
                    Update {
                        launch,
                        payload: Payload::Event(SessionEvent::Breakpoints {
                            session: paused_session,
                            source: path.clone(),
                            breakpoints,
                        }),
                    },
                    cx,
                );
            }
            let controller = &self.debug.controller;
            let ticket = controller.ticket(controller.selected_session().expect("scene stop"));
            if console || matches!(kind, DebugScene::Variables | DebugScene::Attached) {
                let mut threads = vec![Thread {
                    id: 1,
                    name: "Main".into(),
                }];
                if kind == DebugScene::Variables {
                    threads.push(Thread {
                        id: 2,
                        name: "Worker".into(),
                    });
                }
                self.update_debug(
                    Update {
                        launch,
                        payload: Payload::Reply(DebugReply::Threads {
                            ticket,
                            result: Ok(threads),
                        }),
                    },
                    cx,
                );
            }
            let source = Source {
                name: Some(filename.into()),
                path: Some(path.display().to_string()),
            };
            let frames = if test_paused {
                [("rounds fractional tax", 3), ("<module>", 1)]
            } else if (console && kind != DebugScene::Console) || kind == DebugScene::Attached {
                [("start", 4), ("<module>", 8)]
            } else {
                [("start", 3), ("<module>", 7)]
            };
            let frames = frames
                .into_iter()
                .enumerate()
                .map(|(index, (name, line))| StackFrame {
                    id: index as i64,
                    name: name.into(),
                    source: Some(source.clone()),
                    line,
                    column: 1,
                })
                .collect();
            self.update_debug(
                Update {
                    launch,
                    payload: Payload::Reply(DebugReply::Frames {
                        ticket,
                        thread: 1,
                        result: Ok(frames),
                    }),
                },
                cx,
            );
            if matches!(
                kind,
                DebugScene::Variables | DebugScene::Watches | DebugScene::WatchTelex
            ) {
                self.arrange_debug_variables(ticket, cx);
            }
            if console || kind == DebugScene::Attached {
                let frame = self
                    .debug
                    .controller
                    .selected_frame()
                    .expect("debug scene frame");
                self.reply_console_scene(
                    DebugReply::Scopes {
                        ticket,
                        frame,
                        result: Ok(Vec::new()),
                    },
                    cx,
                );
                if console {
                    self.arrange_console_content(kind, window, cx);
                }
            }
            if matches!(kind, DebugScene::Watches | DebugScene::WatchTelex) {
                for (expression, result) in [
                    (
                        "config.host",
                        Ok(EvaluateResult {
                            result: "'localhost'".into(),
                            type_name: Some("string".into()),
                            variables_reference: 0,
                        }),
                    ),
                    (
                        "config.retries + 1",
                        Ok(EvaluateResult {
                            result: "4".into(),
                            type_name: Some("number".into()),
                            variables_reference: 0,
                        }),
                    ),
                    ("request.url", Err("request is not defined".into())),
                ] {
                    let (_, commands) = self.debug.controller.add_watch(expression.into());
                    let [
                        DebugCommand::Evaluate {
                            ticket,
                            purpose,
                            frame,
                            ..
                        },
                    ] = commands.as_slice()
                    else {
                        unreachable!("a paused watch emits an evaluation");
                    };
                    self.update_debug(
                        Update {
                            launch,
                            payload: Payload::Reply(DebugReply::Evaluate {
                                ticket: *ticket,
                                purpose: *purpose,
                                frame: *frame,
                                result,
                            }),
                        },
                        cx,
                    );
                }
                if kind == DebugScene::WatchTelex {
                    self.open_watch_editor(None, window, cx);
                    self.replace_and_mark_text_in_range(None, "tiếng", None, window, cx);
                }
            }
        }
        if matches!(kind, DebugScene::Evaluate | DebugScene::EvaluateTelex)
            && self.debug.evaluate_panel.launch.is_none()
        {
            self.open_evaluate_panel(window, cx);
            if kind == DebugScene::EvaluateTelex {
                self.replace_and_mark_text_in_range(None, "tiếng", None, window, cx);
            } else {
                self.replace_text_in_range(None, "config.retries + 1", window, cx);
                self.submit_evaluate(cx);
                let evaluation = self
                    .debug
                    .evaluate_panel
                    .result
                    .as_ref()
                    .unwrap()
                    .evaluation;
                self.update_debug(
                    Update {
                        launch: evaluation.ticket.launch,
                        payload: Payload::Reply(DebugReply::Evaluate {
                            ticket: evaluation.ticket,
                            frame: evaluation.frame,
                            purpose: evaluation.purpose,
                            result: Ok(EvaluateResult {
                                result: "4".into(),
                                type_name: Some("number".into()),
                                variables_reference: 0,
                            }),
                        }),
                    },
                    cx,
                );
            }
        }
        if kind == DebugScene::QuickEvaluate && self.debug.value_hover.is_none() {
            const EXPRESSION: &str = "config";
            let start = self
                .documents
                .active()
                .and_then(|doc| doc.buffer.as_ref())
                .and_then(|buffer| buffer.serialize().find(EXPRESSION))
                .expect("quick evaluate fixture selection");
            self.focus_editor(window, cx);
            self.select_at(start, false, false, cx);
            self.select_at(start + EXPRESSION.len(), true, false, cx);
            self.quick_evaluate(cx);
            let evaluation = self.debug.value_hover.as_ref().unwrap().result.evaluation;
            self.update_debug(
                Update {
                    launch: evaluation.ticket.launch,
                    payload: Payload::Reply(DebugReply::Evaluate {
                        ticket: evaluation.ticket,
                        frame: evaluation.frame,
                        purpose: evaluation.purpose,
                        result: Ok(EvaluateResult {
                            result: "{host: 'localhost', retries: 3}".into(),
                            type_name: Some("Object".into()),
                            variables_reference: 10,
                        }),
                    }),
                },
                cx,
            );
        }
        if kind == DebugScene::HoverValue && self.debug.value_hover.is_none() {
            self.focus_editor(window, cx);
            let doc = self.documents.active().unwrap();
            let source = doc.buffer.as_ref().unwrap().serialize();
            let start = source.find("config.host").expect("hover fixture member") + "config.".len();
            let key = crate::state::hover::WordKey {
                document: doc.id,
                version: doc.version,
                range: start..start + "host".len(),
                selections: doc.selections.clone(),
            };
            self.diagnostic_hover.point_at(None, Some(key), false, 0);
            let motion = &cx
                .global::<crate::theme_adapter::ThemeAdapter>()
                .scales
                .motion;
            let delay = motion.hover_card_delay_ms as u64;
            self.diagnostic_hover
                .tick(delay, delay, motion.hover_ms as u64);
            self.sync_hover(window, cx);
            if let Some(card) = &self.debug.value_hover {
                let evaluation = card.result.evaluation;
                self.update_debug(
                    Update {
                        launch: evaluation.ticket.launch,
                        payload: Payload::Reply(DebugReply::Evaluate {
                            ticket: evaluation.ticket,
                            frame: evaluation.frame,
                            purpose: evaluation.purpose,
                            result: Ok(EvaluateResult {
                                result: "'localhost'".into(),
                                type_name: Some("string".into()),
                                variables_reference: 0,
                            }),
                        }),
                    },
                    cx,
                );
            }
        }
        cx.notify();
    }

    fn arrange_debug_variables(&mut self, ticket: Ticket, cx: &mut Context<Self>) {
        let frame = self.debug.controller.selected_frame().expect("scene frame");
        let launch = ticket.launch;
        let locals = vec!["scope:Local".into()];
        let config = vec!["scope:Local".into(), "config".into()];
        let variable = |name: &str, value: &str, type_name: &str, variables_reference| Variable {
            name: name.into(),
            value: value.into(),
            type_name: Some(type_name.into()),
            variables_reference,
        };
        self.update_debug(
            Update {
                launch,
                payload: Payload::Reply(DebugReply::Scopes {
                    ticket,
                    frame,
                    result: Ok(vec![
                        Scope {
                            name: "Local".into(),
                            variables_reference: 10,
                            expensive: false,
                        },
                        Scope {
                            name: "Global".into(),
                            variables_reference: 20,
                            expensive: true,
                        },
                    ]),
                }),
            },
            cx,
        );
        for (key, variables) in [
            (
                locals,
                vec![
                    variable("port", "3000", "number", 0),
                    variable("config", "{…}", "Object", 11),
                ],
            ),
            (
                config.clone(),
                vec![
                    variable("host", "'localhost'", "string", 0),
                    variable("retries", "3", "number", 0),
                ],
            ),
        ] {
            self.debug.controller.toggle_variable(&key);
            self.update_debug(
                Update {
                    launch,
                    payload: Payload::Reply(DebugReply::Variables {
                        ticket,
                        frame,
                        key,
                        watch_revision: None,
                        result: Ok(variables),
                    }),
                },
                cx,
            );
        }
        self.debug.controller.variables.select(Some(config));
    }

    fn arrange_attach_picker_scene(
        &mut self,
        kind: DebugScene,
        root: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.attach_picker_live() {
            return;
        }
        let processes = if kind == DebugScene::AttachPickerEmpty {
            Vec::new()
        } else {
            [
                (4242, "--inspect", "server.js", InspectorPort::Fixed(9229)),
                (
                    4241,
                    "--inspect-brk=9230",
                    "worker.js",
                    InspectorPort::Fixed(9230),
                ),
                (4240, "--inspect=9231", "api.js", InspectorPort::Fixed(9231)),
                (
                    4239,
                    "--inspect=9232",
                    "jobs.js",
                    InspectorPort::Fixed(9232),
                ),
                (4238, "--inspect=0", "task.js", InspectorPort::Random),
            ]
            .into_iter()
            .map(|(pid, flag, script, port)| InspectorProcess {
                pid,
                argv: vec![
                    "node".into(),
                    flag.into(),
                    root.join(script).display().to_string(),
                ],
                cwd: Some(root.to_owned()),
                inspector: Inspector {
                    host: "127.0.0.1".into(),
                    port,
                },
            })
            .collect()
        };
        if kind == DebugScene::AttachPicker {
            self.terminal_panel(cx).update(cx, |panel, cx| {
                panel.sessions = vec![Session::scene_with_output(
                    "zsh",
                    Emulator::new(10, 108, false),
                    b"Debugger listening on ws://127.0.0.1:9333/inspector\r\n",
                )];
                cx.notify();
            });
        }
        self.open_attach_picker_with(Some(process_rows(processes, root)), window, cx);
        if kind == DebugScene::AttachPickerTelex {
            self.replace_and_mark_text_in_range(None, "tiếng", None, window, cx);
        }
        self.hold_scene_caret(cx);
        cx.notify();
    }

    fn arrange_console_content(
        &mut self,
        kind: DebugScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match kind {
            DebugScene::Console => {}
            DebugScene::ConsoleRepl => self.arrange_console_repl(cx),
            DebugScene::ConsoleMultiline => {
                self.focus_console_input(window, cx);
                let expression = "({ ...config,\n  retries: config.retries + 1\n})";
                let mut input = LineInput::multiline(expression);
                input.selections = SelectionSet::caret(expression.find(" + 1").unwrap());
                self.debug.console_input.input = input;
            }
            DebugScene::ConsoleTelex => {
                self.focus_console_input(window, cx);
                self.replace_and_mark_text_in_range(None, "tiếng", None, window, cx);
            }
            DebugScene::ConsoleCompletion => {
                self.focus_console_input(window, cx);
                self.arrange_console_completion(cx);
            }
            DebugScene::ConsoleRunning => self.arrange_console_evaluation(
                "process.release.name",
                Ok(("'node'", "string", 0)),
                cx,
            ),
            _ => unreachable!("console scene content"),
        }
        self.hold_scene_caret(cx);
        cx.notify();
    }

    fn arrange_console_repl(&mut self, cx: &mut Context<Self>) {
        let variable = |name: &str, value: &str, type_name: &str, variables_reference| Variable {
            name: name.into(),
            value: value.into(),
            type_name: Some(type_name.into()),
            variables_reference,
        };
        self.arrange_console_evaluation("config.retries + 1", Ok(("4", "number", 0)), cx);
        self.arrange_console_evaluation(
            "({ host: config.host })",
            Ok(("{host: 'localhost'}", "Object", 10)),
            cx,
        );
        self.expand_console_scene_value(variable("host", "'localhost'", "string", 0), cx);
        self.arrange_console_evaluation(
            "request.url",
            Err("ReferenceError: request is not defined"),
            cx,
        );

        let commands = self.debug.controller.event(&SessionEvent::Output {
            session: SessionId::ROOT,
            category: OutputCategory::Console,
            text: String::new(),
            source: None,
            line: None,
            variables_reference: 20,
        });
        let [DebugCommand::ConsoleVariables { entry, .. }] = commands.as_slice() else {
            unreachable!("console scene output object request");
        };
        self.reply_console_scene(
            DebugReply::ConsoleVariables {
                entry: *entry,
                result: Ok(vec![variable("request", "{status: 200}", "Object", 21)]),
            },
            cx,
        );
        self.expand_console_scene_value(variable("status", "200", "number", 0), cx);
    }

    fn arrange_console_evaluation(
        &mut self,
        expression: &str,
        result: Result<(&str, &str, i64), &str>,
        cx: &mut Context<Self>,
    ) {
        let commands = self.debug.controller.console_submit(expression);
        let [
            DebugCommand::ConsoleEvaluate {
                ticket,
                entry,
                frame,
                ..
            },
        ] = commands.as_slice()
        else {
            unreachable!("console scene evaluation request");
        };
        self.reply_console_scene(
            DebugReply::ConsoleEvaluate {
                ticket: *ticket,
                entry: *entry,
                frame: *frame,
                result: result
                    .map(|(value, type_name, variables_reference)| EvaluateResult {
                        result: value.into(),
                        type_name: Some(type_name.into()),
                        variables_reference,
                    })
                    .map_err(str::to_owned),
            },
            cx,
        );
    }

    fn expand_console_scene_value(&mut self, child: Variable, cx: &mut Context<Self>) {
        let controller = &mut self.debug.controller;
        let index = controller.console().len() - 1;
        let Some(RowView::Value { seq, key, .. }) = controller.console_row(index) else {
            unreachable!("console scene object row");
        };
        let key = key.clone();
        let commands = controller.console_toggle(seq, &key);
        let [
            DebugCommand::EvaluateChildren {
                ticket,
                frame,
                purpose,
                ..
            },
        ] = commands.as_slice()
        else {
            unreachable!("console scene children request");
        };
        self.reply_console_scene(
            DebugReply::EvaluateChildren {
                ticket: *ticket,
                frame: *frame,
                purpose: *purpose,
                key,
                result: Ok(vec![child]),
            },
            cx,
        );
    }

    fn arrange_console_completion(&mut self, cx: &mut Context<Self>) {
        self.debug.controller.event(&SessionEvent::Capabilities {
            session: SessionId::ROOT,
            capabilities: Capabilities {
                completions: true,
                ..Default::default()
            },
        });
        self.debug.console_input.input = LineInput::multiline("config.");
        self.debug.request_console_completion();
        let request = self.debug.console_completion.as_ref().unwrap().request;
        self.reply_console_scene(
            DebugReply::Completions {
                request,
                result: Ok([
                    ("host", "property"),
                    ("retries", "property"),
                    ("toString", "method"),
                ]
                .map(|(label, kind)| CompletionItem {
                    label: label.into(),
                    text: None,
                    sort_text: None,
                    kind: Some(kind.into()),
                    start: None,
                    length: None,
                })
                .into()),
            },
            cx,
        );
        self.debug
            .console_completion
            .as_mut()
            .and_then(|completion| completion.list.as_mut())
            .expect("console scene completion list")
            .key("down");
    }

    fn reply_console_scene(&mut self, reply: DebugReply, cx: &mut Context<Self>) {
        self.update_debug(
            Update {
                launch: self.debug.controller.launch_id(),
                payload: Payload::Reply(reply),
            },
            cx,
        );
    }

    pub fn debug_scene_ready(&self, kind: DebugScene) -> bool {
        match kind {
            DebugScene::GutterBreakpoints => self.documents.active().is_some_and(|doc| {
                doc.path.file_name().is_some_and(|name| name == "server.js")
                    && doc.folds.header(0).is_some()
                    && doc.breakpoints.at(0).is_some_and(|line| line.enabled)
                    && doc.breakpoints.at(5).is_some_and(|line| !line.enabled)
                    && doc.changes.at_row(0).is_some()
                    && self
                        .git
                        .marker_root
                        .as_ref()
                        .is_some_and(|root| doc.path.starts_with(root))
                    && !doc.diagnostics.entries.is_empty()
            }),
            DebugScene::WindowPaused => {
                self.debug_dock_ready(DebugTab::Debugger) && self.debug_frames().len() == 2
            }
            DebugScene::Console => {
                self.debug_dock_ready(DebugTab::Console)
                    && !self.debug.controller.console().is_empty()
            }
            DebugScene::WindowEmpty => {
                self.debug_dock_ready(DebugTab::Debugger)
                    && self.debug.controller.phase == Phase::Idle
            }
            DebugScene::PausedLine => self.documents.active().is_some_and(|doc| {
                self.paused_row(doc) == Some(2)
                    && self.debug.controller.verified(&doc.path, 0) == Some(false)
                    && self.debug.controller.verified(&doc.path, 1) == Some(true)
            }),
            DebugScene::Variables => {
                self.debug_dock_ready(DebugTab::Debugger)
                    && self.debug_frames().len() == 2
                    && self.debug.controller.stopped_threads().len() == 2
                    && self.debug.controller.variables.len() == 6
            }
            DebugScene::Watches | DebugScene::WatchTelex => {
                let watches = self.debug.controller.watches();
                self.debug_dock_ready(DebugTab::Debugger)
                    && watches.len() == 3
                    && watches.iter().all(|watch| watch.result.is_some())
                    && (kind != DebugScene::WatchTelex
                        || self.debug.watch_editor.as_ref().is_some_and(|editor| {
                            self.watch_editor_focused()
                                && editor
                                    .input
                                    .composition()
                                    .is_some_and(|mark| mark.text == "tiếng")
                        }))
            }
            DebugScene::Evaluate => self
                .debug
                .evaluate_panel
                .result
                .as_ref()
                .is_some_and(|result| !result.pending && !result.tree.is_empty()),
            DebugScene::EvaluateTelex => {
                self.evaluate_focused()
                    && self
                        .debug
                        .evaluate_panel
                        .input
                        .composition()
                        .is_some_and(|mark| mark.text == "tiếng")
            }
            DebugScene::QuickEvaluate | DebugScene::HoverValue => self
                .visible_value_hover()
                .is_some_and(|result| !result.tree.is_empty()),
            DebugScene::TestPaused => {
                self.debug_dock_ready(DebugTab::Debugger)
                    && self.documents.active().is_some_and(|doc| {
                        doc.name() == crate::test_scenes::DEBUG_TEST_FILE
                            && self.paused_row(doc) == Some(2)
                            && self.debug.controller.verified(&doc.path, 0) == Some(true)
                    })
            }
            DebugScene::ConsoleRepl => {
                self.debug_dock_ready(DebugTab::Console)
                    && matches!(
                        self.debug.controller.console_row(10),
                        Some(RowView::Value {
                            name: Some("status"),
                            ..
                        })
                    )
            }
            DebugScene::ConsoleMultiline => {
                self.debug_console_focused()
                    && self.debug.console_input.input.buffer.line_count() == 3
            }
            DebugScene::ConsoleTelex => {
                self.debug_console_focused()
                    && self
                        .debug
                        .console_input
                        .input
                        .composition()
                        .is_some_and(|mark| mark.text == "tiếng")
            }
            DebugScene::ConsoleCompletion => {
                self.debug_console_focused()
                    && self
                        .debug
                        .console_completion
                        .as_ref()
                        .and_then(|completion| completion.list.as_ref())
                        .is_some_and(|list| list.selected == Some(1))
            }
            DebugScene::ConsoleRunning => {
                let controller = &self.debug.controller;
                self.debug_dock_ready(DebugTab::Console)
                    && matches!(controller.console_input_state(), ConsoleInputState::Running)
                    && matches!(
                        controller.console_row(3),
                        Some(RowView::Value {
                            value: "'node'",
                            ..
                        })
                    )
            }
            DebugScene::AttachPicker | DebugScene::AttachPickerEmpty => {
                self.attach_picker_live()
                    && self
                        .popup
                        .as_ref()
                        .is_some_and(|popup| popup.state.selected == Some(0))
            }
            DebugScene::AttachPickerTelex => {
                self.attach_picker_live()
                    && self
                        .line_input
                        .as_ref()
                        .and_then(LineInput::composition)
                        .is_some_and(|mark| mark.text == "tiếng")
            }
            DebugScene::Attached => {
                self.debug_dock_ready(DebugTab::Debugger)
                    && self.debug.controller.attached()
                    && self.debug.controller.phase == Phase::Stopped
                    && !self.debug_frames().is_empty()
                    && !self.debug.controller.scopes_pending
            }
        }
    }

    fn debug_dock_ready(&self, tab: DebugTab) -> bool {
        self.dock.showing(ToolWindowId::Debug) && self.debug.tab == tab
    }
}

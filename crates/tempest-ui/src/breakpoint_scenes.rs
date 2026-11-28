use crate::{
    debug::{Payload, Update},
    debug_panel::DebugTab,
    foundation::Foundation,
    state::{
        breakpoints::{BreakpointKind, Lines, Options},
        breakpoints_list::{EXCEPTION_GROUP, Row},
        debug::{DebugReply, LaunchKind, LaunchRequest, Phase},
        dock::ToolWindowId,
        scenes::BreakpointScene,
    },
};
use gpui::{Context, EntityInputHandler, Window};
use std::path::Path;
use tempest_dap::{
    SessionEvent, SessionId,
    protocol::{Breakpoint, Capabilities, ExceptionFilter},
};

pub const KINDS_FILE: &str = "breakpoints.js";
pub const KINDS_SOURCE: &str = "\
const port = 3000;
const retries = 3;
const host = 'localhost';
const url = `http://${host}:${port}`;
const timeout = 500;
const settings = { url, retries, timeout };
console.log(settings.url);
console.log(settings.retries);
console.log(settings.timeout);
";

pub const LIST_SECOND_FILE: &str = "worker.js";

const KIND_ROWS: usize = 9;

impl Foundation {
    pub fn arrange_breakpoint_scene(
        &mut self,
        kind: BreakpointScene,
        root: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match kind {
            BreakpointScene::GutterKinds => self.arrange_gutter_kinds(root, window, cx),
            BreakpointScene::List
            | BreakpointScene::ListEmpty
            | BreakpointScene::ListExceptions => {
                self.arrange_breakpoint_list_scene(kind, root, window, cx);
            }
            kind => self.arrange_breakpoint_popover_scene(kind, root, window, cx),
        }
    }

    fn arrange_gutter_kinds(&mut self, root: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if self.project_root.as_deref() != Some(root) {
            self.open_project(root.to_owned(), cx);
            window.set_window_title(&crate::project_switch::window_title(root));
        }
        let path = root.join(KINDS_FILE);
        let Some(doc) = self.documents.active().filter(|doc| doc.path == path) else {
            self.open_document(path, cx);
            return;
        };
        if doc.buffer.is_none() || !self.active_syntax_ready() || self.debug.controller.live() {
            return;
        }
        let id = doc.id;
        self.focus_editor(window, cx);
        self.select_at(0, false, false, cx);
        let lines = &mut self.documents.get_mut(id).unwrap().breakpoints;
        for row in 0..KIND_ROWS {
            lines.toggle(row);
            lines.set_options(
                row,
                match row / 3 {
                    0 => Options::default(),
                    1 => Options {
                        condition: Some("retries > 1".into()),
                        ..Options::default()
                    },
                    _ => Options {
                        log_message: Some("Server settings: {settings}".into()),
                        ..Options::default()
                    },
                },
            );
            if row % 3 == 2 {
                lines.toggle_enabled(row);
            }
        }
        let confirmed = lines
            .requests()
            .map(|bp| Breakpoint {
                id: Some(i64::from(bp.line)),
                verified: (bp.line - 1).is_multiple_of(3),
                message: None,
                source: None,
                line: Some(bp.line),
            })
            .collect();
        self.debug.controller.launch(LaunchRequest {
            name: "Breakpoint kinds".into(),
            root: root.to_owned(),
            target: LaunchKind::Program(path.clone()),
            args: Vec::new(),
            cwd: root.to_owned(),
            breakpoints: self.breakpoint_requests(),
            exception_filters: Vec::new(),
        });
        let launch = self.debug.controller.launch_id();
        for payload in [
            Payload::Reply(DebugReply::Started),
            Payload::Event(SessionEvent::Breakpoints {
                session: SessionId::ROOT,
                source: path,
                breakpoints: confirmed,
            }),
        ] {
            self.update_debug(Update { launch, payload }, cx);
        }
    }

    pub fn breakpoint_scene_ready(&self, kind: BreakpointScene) -> bool {
        match kind {
            BreakpointScene::GutterKinds => self.gutter_kinds_ready(),
            BreakpointScene::List
            | BreakpointScene::ListEmpty
            | BreakpointScene::ListExceptions => self.breakpoint_list_scene_ready(kind),
            kind => self.breakpoint_popover_scene_ready(kind),
        }
    }

    fn gutter_kinds_ready(&self) -> bool {
        let Some(doc) = self.documents.active() else {
            return false;
        };
        let visible = &doc.viewport.borrow().visible;
        let debug = &self.debug.controller;
        doc.path.file_name().is_some_and(|name| name == KINDS_FILE)
            && self.active_syntax_ready()
            && visible.start == 0
            && visible.end >= KIND_ROWS
            && debug.phase == Phase::Running
            && [
                BreakpointKind::Line,
                BreakpointKind::Conditional,
                BreakpointKind::Logpoint,
            ]
            .into_iter()
            .enumerate()
            .all(|(group, kind)| {
                (0..3).all(|state| {
                    doc.breakpoints.at(group * 3 + state).is_some_and(|bp| {
                        bp.options.kind() == kind
                            && bp.enabled == (state != 2)
                            && (state == 2
                                || debug.verified(&doc.path, group * 2 + state) == Some(state == 0))
                    })
                })
            })
    }

    fn arrange_breakpoint_popover_scene(
        &mut self,
        kind: BreakpointScene,
        root: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.project_root.as_deref() != Some(root) {
            self.open_project(root.to_owned(), cx);
            window.set_window_title(&crate::project_switch::window_title(root));
        }
        let path = root.join(KINDS_FILE);
        let Some(doc) = self.documents.active().filter(|doc| doc.path == path) else {
            self.open_document(path, cx);
            return;
        };
        let row = 3;
        if self.breakpoint_popover.is_some()
            || !self.active_syntax_ready()
            || self.breakpoint_geometry(row, window, cx).is_none()
        {
            return;
        }
        let create_logpoint = kind == BreakpointScene::PopoverLogpoint;
        if !create_logpoint {
            let conditional = matches!(
                kind,
                BreakpointScene::Popover | BreakpointScene::PopoverUnsupported
            );
            let id = doc.id;
            let lines = &mut self.documents.get_mut(id).unwrap().breakpoints;
            if lines.at(row).is_none() {
                lines.toggle(row);
            }
            lines.set_options(
                row,
                Options {
                    condition: conditional.then(|| "retries > 1".into()),
                    hit_condition: (kind == BreakpointScene::Popover).then(|| ">= 3".into()),
                    log_message: None,
                },
            );
        }
        if kind == BreakpointScene::PopoverUnsupported && !self.debug.controller.live() {
            self.debug.controller.launch(LaunchRequest {
                name: "Breakpoint support".into(),
                root: root.to_owned(),
                target: LaunchKind::Program(path.clone()),
                args: Vec::new(),
                cwd: root.to_owned(),
                breakpoints: self.breakpoint_requests(),
                exception_filters: Vec::new(),
            });
            let launch = self.debug.controller.launch_id();
            let line = row as u32 + 1;
            for payload in [
                Payload::Reply(DebugReply::Started),
                Payload::Event(SessionEvent::Breakpoints {
                    session: SessionId::ROOT,
                    source: path,
                    breakpoints: vec![Breakpoint {
                        id: None,
                        verified: false,
                        line: Some(line),
                        message: Some(
                            tempest_dap::protocol::UNSUPPORTED_CONDITIONAL_BREAKPOINTS.into(),
                        ),
                        source: None,
                    }],
                }),
            ] {
                self.update_debug(Update { launch, payload }, cx);
            }
        }
        self.open_breakpoint_popover(row, create_logpoint, window, cx);
        if kind == BreakpointScene::PopoverTelex {
            self.replace_and_mark_text_in_range(None, "tiếng", None, window, cx);
        }
        self.hold_scene_caret(cx);
    }

    fn breakpoint_popover_scene_ready(&self, kind: BreakpointScene) -> bool {
        self.breakpoint_popover
            .as_ref()
            .is_some_and(|popup| popup.painted())
            && self.breakpoint_popover_focused()
            && self.active_syntax_ready()
            && (kind != BreakpointScene::PopoverTelex || self.input_composition().is_some())
            && (kind != BreakpointScene::PopoverUnsupported
                || self.breakpoint_popover_warning().is_some())
    }

    fn arrange_breakpoint_list_scene(
        &mut self,
        kind: BreakpointScene,
        root: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.project_root.as_deref() != Some(root) {
            self.open_project(root.to_owned(), cx);
            window.set_window_title(&crate::project_switch::window_title(root));
        }
        let path = root.join(KINDS_FILE);
        let Some(doc) = self.documents.active().filter(|doc| doc.path == path) else {
            self.open_document(path, cx);
            return;
        };
        if doc.buffer.is_none() || !self.active_syntax_ready() {
            return;
        }
        let id = doc.id;
        if kind == BreakpointScene::ListExceptions && !self.debug.controller.live() {
            self.documents.get_mut(id).unwrap().breakpoints.toggle(2);
            self.debug.controller.toggle_exception_filter("uncaught");
            self.debug.controller.launch(LaunchRequest {
                name: "Exception breakpoints".into(),
                root: root.to_owned(),
                target: LaunchKind::Program(path.clone()),
                args: Vec::new(),
                cwd: root.to_owned(),
                breakpoints: self.breakpoint_requests(),
                exception_filters: Vec::new(),
            });
            let exception_filters = [
                (
                    "all",
                    "Caught Exceptions",
                    "Pause when an exception is thrown",
                ),
                (
                    "uncaught",
                    "Uncaught Exceptions",
                    "Pause when an exception escapes handling",
                ),
            ]
            .map(|(filter, label, description)| ExceptionFilter {
                filter: filter.into(),
                label: label.into(),
                description: Some(description.into()),
                default: false,
            })
            .into();
            let launch = self.debug.controller.launch_id();
            for payload in [
                Payload::Reply(DebugReply::Started),
                Payload::Event(SessionEvent::Capabilities {
                    session: SessionId::ROOT,
                    capabilities: Capabilities {
                        exception_filters,
                        ..Default::default()
                    },
                }),
            ] {
                self.update_debug(Update { launch, payload }, cx);
            }
        }
        if kind == BreakpointScene::List && !self.debug.controller.live() {
            let lines = &mut self.documents.get_mut(id).unwrap().breakpoints;
            for row in 0..4 {
                lines.toggle(row);
            }
            lines.set_options(
                1,
                Options {
                    condition: Some("retries > 1".into()),
                    hit_condition: Some(">= 3".into()),
                    ..Options::default()
                },
            );
            lines.set_options(
                2,
                Options {
                    log_message: Some("Server settings: {settings}".into()),
                    ..Options::default()
                },
            );
            lines.toggle_enabled(3);
            let confirmed = lines
                .requests()
                .map(|bp| Breakpoint {
                    id: Some(i64::from(bp.line)),
                    verified: bp.line != 1,
                    message: (bp.line == 1).then(|| "No executable code on this line".into()),
                    source: None,
                    line: Some(bp.line),
                })
                .collect();
            let mut parked = Lines::default();
            parked.toggle(1);
            self.documents
                .breakpoints
                .park(root.join(LIST_SECOND_FILE), parked);

            self.debug.controller.launch(LaunchRequest {
                name: "Breakpoints".into(),
                root: root.to_owned(),
                target: LaunchKind::Program(path.clone()),
                args: Vec::new(),
                cwd: root.to_owned(),
                breakpoints: self.breakpoint_requests(),
                exception_filters: Vec::new(),
            });
            let launch = self.debug.controller.launch_id();
            for payload in [
                Payload::Reply(DebugReply::Started),
                Payload::Event(SessionEvent::Breakpoints {
                    session: SessionId::ROOT,
                    source: path,
                    breakpoints: confirmed,
                }),
            ] {
                self.update_debug(Update { launch, payload }, cx);
            }
        }
        self.show_breakpoints(window, cx);
        self.sync_breakpoints_list();
        self.hold_scene_caret(cx);
        if kind == BreakpointScene::List {
            let tree = &mut self.debug.breakpoints.tree;
            if let Some(group) = tree.rows().iter().find(|row| {
                row.expanded
                    && matches!(
                        tree.get(&row.key),
                        Some(Row::File { path, .. }) if path == Path::new(LIST_SECOND_FILE)
                    )
            }) {
                tree.toggle(&group.key.clone());
            }
            let exceptions = vec![EXCEPTION_GROUP.into()];
            if tree.expanded().contains(&exceptions) {
                tree.toggle(&exceptions);
            }
            tree.select(tree.rows().iter().find_map(|row| {
                matches!(tree.get(&row.key), Some(Row::Line(_))).then(|| row.key.clone())
            }));
            cx.notify();
        }
    }

    fn breakpoint_list_scene_ready(&self, kind: BreakpointScene) -> bool {
        if self.debug.tab != DebugTab::Breakpoints
            || !self.dock.showing(ToolWindowId::Debug)
            || !self.active_syntax_ready()
        {
            return false;
        }
        let tree = &self.debug.breakpoints.tree;
        if kind == BreakpointScene::ListEmpty {
            return !self.debug.controller.live()
                && matches!(tree.rows(), [exceptions, _, _] if exceptions.expanded);
        }
        if kind == BreakpointScene::ListExceptions {
            let [exceptions, caught, uncaught, file, line] = tree.rows() else {
                return false;
            };
            return exceptions.expanded
                && matches!(tree.get(&caught.key), Some(Row::ExceptionFilter(filter)) if filter.filter == "all" && filter.description.is_some())
                && matches!(tree.get(&uncaught.key), Some(Row::ExceptionFilter(filter)) if filter.filter == "uncaught" && filter.description.is_some())
                && !self.debug.controller.exception_enabled("all")
                && self.debug.controller.exception_enabled("uncaught")
                && matches!(tree.get(&file.key), Some(Row::File { count: 1, .. }))
                && matches!(tree.get(&line.key), Some(Row::Line(_)));
        }
        let [
            exceptions,
            first,
            selected,
            condition,
            logpoint,
            disabled,
            second,
        ] = tree.rows()
        else {
            return false;
        };
        !exceptions.expanded
            && first.expanded
            && second.expandable
            && !second.expanded
            && tree.selected() == Some(&selected.key)
            && matches!(tree.get(&selected.key), Some(Row::Line(line)) if line.message.is_some())
            && matches!(tree.get(&condition.key), Some(Row::Line(line)) if line.summary.starts_with("if "))
            && matches!(tree.get(&logpoint.key), Some(Row::Line(line)) if line.summary.starts_with("log "))
            && matches!(tree.get(&disabled.key), Some(Row::Line(line)) if !line.enabled)
    }
}

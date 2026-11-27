use crate::{
    debug::{Payload, Update},
    foundation::Foundation,
    state::{
        breakpoints::{BreakpointKind, Options},
        debug::{DebugReply, LaunchKind, LaunchRequest, Phase},
        scenes::BreakpointScene,
    },
};
use gpui::{Context, Window};
use std::path::Path;
use tempest_dap::{SessionEvent, SessionId, protocol::Breakpoint};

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
}

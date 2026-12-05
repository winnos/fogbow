//! The automatic code-action request and its inline editor control.
use crate::{
    foundation::Foundation,
    state::{
        actions::ActionId,
        analysis::Passive,
        diagnostics::gutter_marker,
        documents::{Document, DocumentId},
        intention_bulb::{Bulb, Caret, Probe, Target},
        lsp::{Answer, Query},
        theme::{Color, Colors},
        tooltip::{Content, Rect},
    },
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{prelude::*, *};
use std::time::Duration;
use tempest_lsp::code_action::{Action, Trigger};
use tempest_lsp::web::ServerKind;

const IDLE: Duration = Duration::from_millis(250);
const BUTTON: &str = "intention-bulb";

#[derive(Default)]
pub(crate) struct IntentionBulb {
    probe: Option<Probe>,
    task: Option<Task<()>>,
    scene: Option<(DocumentId, u64, Bulb)>,
    visible_diagnostics_revision: Option<u64>,
}

impl IntentionBulb {
    fn refresh_severity(&mut self, doc: &Document, server: Option<ServerKind>) {
        let revision = doc.diagnostics.revision;
        if self.visible_diagnostics_revision == Some(revision) {
            return;
        }
        if let Some(probe) = self.probe.as_mut()
            && let Some(actions) = &probe.actions
            && let Some(buffer) = &doc.buffer
        {
            let severity = gutter_marker(&doc.diagnostics.entries, buffer, probe.caret.line);
            probe.bulb = Bulb::from_actions(actions, severity, server);
            self.visible_diagnostics_revision = Some(revision);
        }
    }
}

impl Foundation {
    pub(crate) fn cached_intentions(&self, target: &Target) -> Option<&[Action]> {
        let probe = self.intention_bulb.probe.as_ref()?;
        (probe.caret.target == *target
            && self.intention_probe_caret().as_ref() == Some(&probe.caret))
        .then_some(probe.actions.as_deref())
        .flatten()
    }

    pub(crate) fn refresh_intention_bulb(&mut self, target: &Target, actions: &[Action]) {
        let server = self.web_action_server_kind(target.document);
        let Some(probe) = self.intention_bulb.probe.as_mut() else {
            return;
        };
        let Some(doc) = self.documents.active() else {
            return;
        };
        if &probe.caret.target == target
            && probe.caret.diagnostics_revision == diagnostics_revision(doc, server)
        {
            probe.actions = Some(actions.to_vec());
            self.intention_bulb.visible_diagnostics_revision = None;
            self.intention_bulb.refresh_severity(doc, server);
        }
    }

    fn intention_probe_caret(&self) -> Option<Caret> {
        let doc = self.documents.active()?;
        if !self.analysis_allows(Passive::IntentionProbe, doc)
            || self.composition().is_some()
            || self.input.drag.is_some()
        {
            return None;
        }
        let target = self.intentions_target()?;
        let server = self.web_action_server_kind(doc.id);
        let (version, _) = match server {
            Some(kind) => self.web_document_version(kind, &target.key)?,
            None => *self
                .lsp_versions
                .get(&(self.lsp_status.server?, target.key.clone()))?,
        };
        if target.version != version {
            return None;
        }
        Some(Caret {
            line: doc.buffer.as_ref()?.byte_to_line(target.selection.head),
            diagnostics_revision: diagnostics_revision(doc, server),
            target,
        })
    }

    fn intention_bulb_blocked(&self) -> bool {
        !self.editor_focused()
            || self
                .documents
                .active
                .is_some_and(|id| self.rename.holds(id))
            || self.text_target().is_some()
            || self.popup.is_some()
            || self.hunk_popup.is_some()
            || self.diagnostic_hover_visible()
            || self.signature.showing.is_some()
            || self.debug.evaluate_panel.launch.is_some()
            || self
                .documents
                .active()
                .and_then(|doc| doc.completion.showing.as_ref())
                .is_some_and(|list| {
                    !list.view.is_empty() || (list.manual && list.payload.is_empty())
                })
    }

    pub(crate) fn sync_intention_bulb(&mut self, cx: &mut Context<Self>) {
        if let Some((id, version, _)) = self.intention_bulb.scene {
            if self
                .documents
                .active()
                .is_some_and(|doc| doc.id == id && doc.version == version)
            {
                return;
            }
            self.intention_bulb.scene = None;
        }
        let Some(caret) = self.intention_probe_caret() else {
            self.intention_bulb = IntentionBulb::default();
            return;
        };
        if self.intention_bulb.probe.as_ref().map(|p| &p.caret) != Some(&caret) {
            self.intention_bulb.task = None;
            self.intention_bulb.probe = Some(Probe {
                caret: caret.clone(),
                actions: None,
                bulb: None,
            });
        } else if let Some(doc) = self.documents.active() {
            let server = self.web_action_server_kind(doc.id);
            self.intention_bulb.refresh_severity(doc, server);
        }
        if self.intention_bulb_blocked() {
            self.intention_bulb.task = None;
            return;
        }
        if self.intention_bulb.task.is_some()
            || self
                .intention_bulb
                .probe
                .as_ref()
                .is_some_and(|p| p.actions.is_some())
        {
            return;
        }
        let idle = cx.background_executor().timer(IDLE);
        self.intention_bulb.task = Some(cx.spawn(async move |this, cx| {
            idle.await;
            let incoming = this
                .update(cx, |this, _| {
                    if this.intention_bulb_blocked()
                        || this.intention_probe_caret().as_ref() != Some(&caret)
                    {
                        return None;
                    }
                    let selection = caret.target.selection;
                    let range = selection.range();
                    let doc = this.documents.active()?;
                    let buffer = doc.buffer.as_ref()?;
                    // The session takes diagnostic context from the start of the range.
                    let range = if buffer.byte_to_line(range.start) == caret.line {
                        range
                    } else {
                        selection.head..selection.head
                    };
                    this.intentions_request(
                        &caret.target,
                        Query::CodeActions {
                            range,
                            only: vec!["quickfix".into(), "refactor".into()],
                            trigger: Trigger::Automatic,
                        },
                    )
                })
                .ok()
                .flatten();
            let actions = match incoming {
                Some(incoming) => match incoming.await {
                    Ok(Ok(Answer::CodeActions(actions))) => actions,
                    _ => Vec::new(),
                },
                None => Vec::new(),
            };
            let _ = this.update(cx, |this, cx| {
                this.intention_bulb.task = None;
                if !this.intention_bulb_blocked()
                    && this.intention_probe_caret().as_ref() == Some(&caret)
                {
                    this.refresh_intention_bulb(&caret.target, &actions);
                    cx.notify();
                }
            });
        }));
    }

    fn intention_bulb_kind(&self) -> Option<Bulb> {
        let doc = self.documents.active()?;
        if self.intention_bulb_blocked()
            || self.composition().is_some()
            || doc.read_only_reason.is_some()
        {
            return None;
        }
        if let Some((id, version, kind)) = self.intention_bulb.scene {
            return (id == doc.id && version == doc.version).then_some(kind);
        }
        self.intention_bulb.probe.as_ref()?.bulb
    }

    pub(crate) fn intention_bulb_bounds(
        &self,
        a: &ThemeAdapter,
        window: &Window,
        cx: &App,
    ) -> Option<(Rect, Rect)> {
        let doc = self.documents.active()?;
        let buffer = doc.buffer.as_ref()?;
        let line = buffer.byte_to_line(doc.selections.selections.first()?.head);
        let start = buffer.line_to_byte(line);
        let end = if line + 1 < buffer.line_count() {
            buffer.line_to_byte(line + 1) - 1
        } else {
            buffer.len_bytes()
        };
        let (anchor, area) = self.caret_anchor_rect(end, window, cx)?;
        if anchor.y < area.y || anchor.y + anchor.height > area.y + area.height {
            return None;
        }
        let (first, _) = self.caret_anchor_rect(start, window, cx)?;
        let text_left = first.x + doc.viewport.borrow().x;
        let s = &a.scales;
        let width = s.metric.icon_sm + s.space.step_1 * 2.;
        let right = area.x + area.width - s.metric.scrollbar_width - s.space.step_1;
        if anchor.x < text_left || text_left + width > right {
            return None;
        }
        let code = &s.typography.code_md;
        let text = window.text_system();
        let font = text.resolve_font(&a.font(true, code, false));
        let gap = text
            .ch_advance(font, length(code.size))
            .map_or(s.space.step_2, f32::from);
        Some((
            Rect {
                x: (anchor.x + gap).min(right - width),
                y: anchor.y,
                width,
                height: anchor.height,
            },
            area,
        ))
    }

    pub(crate) fn render_intention_bulb(
        &self,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let kind = self.intention_bulb_kind()?;
        let (bounds, area) = self.intention_bulb_bounds(a, window, cx)?;
        let s = &a.scales;
        let c = &a.theme.color;
        let button = div()
            .id(BUTTON)
            .debug_selector(|| BUTTON.into())
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .bg(color(c.surface_raised))
            .rounded(length(s.radius.full))
            .hover(|el| el.bg(color(c.fill_hover)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, window, cx| {
                this.tooltips.hide_on_input();
                this.open_intentions_at(true, window, cx);
                cx.stop_propagation();
            }))
            .child(
                svg()
                    .path("icons/lightbulb.svg")
                    .size(length(s.metric.icon_sm))
                    .text_color(color(kind.color(c))),
            );
        Some(
            div()
                .absolute()
                .left(length(bounds.x - area.x))
                .top(length(bounds.y - area.y))
                .w(length(bounds.width))
                .h(length(bounds.height))
                .child(self.tooltips.anchor(
                    BUTTON,
                    Content::Action(ActionId::ShowContextActions),
                    button,
                    a,
                )),
        )
    }

    pub(crate) fn seed_intention_bulb_scene(
        &mut self,
        document: DocumentId,
        version: u64,
        kind: Bulb,
    ) {
        self.intention_bulb = IntentionBulb {
            scene: Some((document, version, kind)),
            ..IntentionBulb::default()
        };
    }

    pub(crate) fn intention_bulb_scene_ready(&self, kind: Bulb) -> bool {
        self.intention_bulb
            .scene
            .is_some_and(|(_, _, current)| current == kind)
            && self.tooltips.has_target(BUTTON)
    }
}

fn diagnostics_revision(doc: &Document, server: Option<ServerKind>) -> u64 {
    if server.is_some() {
        return doc.diagnostics.revision;
    }
    doc.typescript_diagnostics_revision
}

impl Bulb {
    fn color(self, colors: &Colors) -> Color {
        match self {
            Self::Available => colors.intention_bulb,
            Self::Error => colors.intention_bulb_error,
        }
    }
}

#[cfg(test)]
#[path = "intention_bulb_tests.rs"]
mod intention_bulb_tests;

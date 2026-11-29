use crate::{
    foundation::Foundation,
    state::{documents::Document, scenes::InsightScene},
};
use gpui::{Context, EntityInputHandler, Window};
use std::path::Path;
use tempest_lsp::inlay_hints::Kind;
use tempest_text::{Selection, SelectionSet};

const INLAY_FILE: &str = "src/insight/inlay.ts";
const TELEX_MARK: &str = "tiế";

struct InlayAnchors {
    first_argument: usize,
    second_argument: usize,
}

impl InlayAnchors {
    fn selections(&self) -> [Selection; 2] {
        [
            Selection::caret(self.second_argument),
            Selection {
                anchor: self.first_argument - 1,
                head: self.first_argument + "500".len(),
            },
        ]
    }
}

impl Foundation {
    pub fn arrange_insight_scene(
        &mut self,
        scene: InsightScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use InsightScene::*;
        if !matches!(scene, Hints | HintsDefaults | HintsTelex) {
            return;
        }
        let Some(root) = &self.project_root else {
            return;
        };
        let path = root.join(INLAY_FILE);
        let Some(doc) = self
            .documents
            .active()
            .filter(|doc| doc.matches_file_path(&path))
        else {
            self.open_document(path, cx);
            return;
        };
        if doc.buffer.is_none() {
            return;
        }
        if !self.editor_focused() {
            self.focus_editor(window, cx);
        }
        if scene == Hints && !self.settings.inlay_variable_types {
            self.settings.inlay_variable_types = true;
            cx.notify();
            return;
        }
        let Some((doc, anchors)) = self.inlay_scene_hints(&path, scene == Hints) else {
            return;
        };
        match scene {
            Hints => {
                let doc = self.documents.get_mut(doc.id).unwrap();
                doc.selections = SelectionSet {
                    selections: anchors.selections().into(),
                };
                doc.viewport.borrow_mut().reveal_caret = true;
                self.reset_caret(cx);
            }
            HintsTelex if self.composition().is_none() => {
                self.select_at(anchors.first_argument, false, false, cx);
                self.replace_and_mark_text_in_range(None, TELEX_MARK, Some(3..3), window, cx);
            }
            _ => {}
        }
        self.document_scene_ready = true;
        self.hold_scene_caret(cx);
        cx.notify();
    }

    pub fn insight_scene_ready(&self, scene: InsightScene) -> bool {
        use InsightScene::*;
        if !matches!(scene, Hints | HintsDefaults | HintsTelex)
            || !self.document_scene_ready
            || !self.editor_focused()
        {
            return false;
        }
        let Some(root) = &self.project_root else {
            return false;
        };
        let Some((doc, anchors)) = self.inlay_scene_hints(&root.join(INLAY_FILE), scene == Hints)
        else {
            return false;
        };
        match scene {
            Hints => doc.selections.selections == anchors.selections(),
            HintsTelex => self.composition().is_some_and(|composition| {
                composition.range == (anchors.first_argument..anchors.first_argument)
                    && composition.text == TELEX_MARK
            }),
            HintsDefaults => true,
            _ => false,
        }
    }

    fn inlay_scene_hints(&self, path: &Path, all_kinds: bool) -> Option<(&Document, InlayAnchors)> {
        if !self.language_server_settled() || !self.inlay_hints_settled() {
            return None;
        }
        let doc = self
            .documents
            .active()
            .filter(|doc| doc.matches_file_path(path))?;
        let buffer = doc.buffer.as_ref()?;
        let covered = doc.inlay_hints.covered()?;
        let visible = doc.viewport.borrow().visible.clone();
        if visible.is_empty()
            || !doc.folds.map().runs(visible).all(|run| {
                covered.start <= buffer.line_to_byte(run.start)
                    && buffer.line_to_byte(run.end) <= covered.end
            })
        {
            return None;
        }

        // Return and variable hints share an LSP kind. Check their separate source anchors.
        let text = buffer.to_string();
        let first_argument = text.find("retryDelays(500")? + "retryDelays(".len();
        let second_argument = text.find("retryDelays(250")? + "retryDelays(".len();
        let returns = text.find("attempts: number)")? + "attempts: number)".len();
        let enum_member = text.find("Immediate,")? + "Immediate".len();
        let default_delays = text.find("defaultDelays =")? + "defaultDelays".len();
        let retry_schedule = text.find("retrySchedule =")? + "retrySchedule".len();
        let hints = doc.inlay_hints.snapshot();
        let has = |byte, kind| {
            hints
                .on_row(byte..=byte)
                .iter()
                .any(|hint| hint.kind == kind)
        };
        (has(first_argument, Kind::Parameter)
            && has(second_argument, Kind::Parameter)
            && has(returns, Kind::Type)
            && has(enum_member, Kind::Other)
            && has(default_delays, Kind::Type) == all_kinds
            && (all_kinds || !has(retry_schedule, Kind::Type)))
        .then_some((
            doc,
            InlayAnchors {
                first_argument,
                second_argument,
            },
        ))
    }
}

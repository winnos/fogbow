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
const PEEK_FILE: &str = "src/insight/peek.ts";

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
        if matches!(scene, TypeInfo | TypeInfoSelection | TypeInfoEmpty) {
            self.arrange_type_info_scene(scene, window, cx);
            return;
        }
        if matches!(
            scene,
            QuickDefinition | QuickDefinitionMulti | QuickDefinitionEmpty
        ) {
            self.arrange_quick_definition_scene(scene, window, cx);
            return;
        }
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
        if matches!(scene, TypeInfo | TypeInfoSelection | TypeInfoEmpty) {
            return self.type_info_scene_ready(scene);
        }
        if matches!(
            scene,
            QuickDefinition | QuickDefinitionMulti | QuickDefinitionEmpty
        ) {
            return self.quick_definition_scene_ready(scene);
        }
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

    fn arrange_type_info_scene(
        &mut self,
        scene: InsightScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.document_scene_ready {
            return;
        }
        let Some(path) = self.type_info_scene_path() else {
            return;
        };
        let Some(doc) = self
            .documents
            .active()
            .filter(|doc| doc.matches_file_path(&path))
        else {
            self.open_document(path, cx);
            return;
        };
        if !self.editor_focused() {
            self.focus_editor(window, cx);
            return;
        }
        let Some(buffer) = &doc.buffer else {
            return;
        };
        // A cold server can answer hover before it resolves imports. The first
        // visible inlay response waits for the configured project to load.
        if doc.syntax.tree(doc.version).is_none() || !self.type_info_scene_hints_ready(doc) {
            return;
        }
        let text = buffer.to_string();
        let range = match scene {
            InsightScene::TypeInfo => text.find("formatSize(5)").map(|start| start + 1..start + 1),
            InsightScene::TypeInfoSelection => text
                .find("parcel.size")
                .map(|start| start..start + "parcel.size".len()),
            InsightScene::TypeInfoEmpty => text.find(" + ").map(|start| start + 1..start + 1),
            _ => None,
        };
        let Some(range) = range else {
            return;
        };
        self.select_at(range.start, false, false, cx);
        if !range.is_empty() {
            self.select_at(range.end, true, false, cx);
        }
        if self.show_type_info(cx) {
            self.document_scene_ready = true;
            self.hold_scene_caret(cx);
        }
    }

    fn type_info_scene_ready(&self, scene: InsightScene) -> bool {
        use crate::state::type_info::Content;

        if !self.document_scene_ready || !self.editor_focused() {
            return false;
        }
        let Some(path) = self.type_info_scene_path() else {
            return false;
        };
        let Some(doc) = self
            .documents
            .active()
            .filter(|doc| doc.matches_file_path(&path))
        else {
            return false;
        };
        let Some(card) = &self.type_info.card else {
            return false;
        };
        self.type_info_scene_hints_ready(doc)
            && matches!(
                (scene, &card.content),
                (
                    InsightScene::TypeInfo | InsightScene::TypeInfoSelection,
                    Content::Type(_)
                ) | (InsightScene::TypeInfoEmpty, Content::Empty)
            )
    }

    fn type_info_scene_path(&self) -> Option<std::path::PathBuf> {
        self.canonical_file_operation_root
            .as_ref()
            .or(self.project_root.as_ref())
            .map(|root| root.join(PEEK_FILE))
    }

    fn type_info_scene_hints_ready(&self, doc: &Document) -> bool {
        if !self.language_server_settled() || !self.inlay_hints_settled() {
            return false;
        }
        let (Some(buffer), Some(covered)) = (doc.buffer.as_ref(), doc.inlay_hints.covered()) else {
            return false;
        };
        let visible = doc.viewport.borrow().visible.clone();
        !visible.is_empty()
            && doc.folds.map().runs(visible).all(|run| {
                covered.start <= buffer.line_to_byte(run.start)
                    && buffer.line_to_byte(run.end) <= covered.end
            })
    }

    fn arrange_quick_definition_scene(
        &mut self,
        scene: InsightScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.document_scene_ready {
            return;
        }
        let Some(path) = self.type_info_scene_path() else {
            return;
        };
        let Some(doc) = self
            .documents
            .active()
            .filter(|doc| doc.matches_file_path(&path))
        else {
            self.open_document(path, cx);
            return;
        };
        if !self.editor_focused() {
            self.focus_editor(window, cx);
            return;
        }
        // Wait for the configured project to load before asking for definitions
        // of imported symbols. The visible hint response confirms it is ready.
        if !self.type_info_scene_hints_ready(doc) {
            return;
        }
        let text = doc.buffer.as_ref().unwrap().to_string();
        let (marker, offset) = match scene {
            InsightScene::QuickDefinition => ("formatSize(5)", 1),
            InsightScene::QuickDefinitionMulti => ("manifest: Manifest", "manifest: M".len()),
            InsightScene::QuickDefinitionEmpty => (" + 1", " + ".len()),
            _ => return,
        };
        let Some(start) = text.find(marker) else {
            return;
        };
        self.select_at(start + offset, false, false, cx);
        if self.show_quick_definition(window, cx) {
            self.document_scene_ready = true;
            self.hold_scene_caret(cx);
        }
    }

    fn quick_definition_scene_ready(&self, scene: InsightScene) -> bool {
        use crate::state::quick_definition::Status;

        if !self.document_scene_ready || !self.editor_focused() {
            return false;
        }
        let Some(path) = self.type_info_scene_path() else {
            return false;
        };
        let Some(doc) = self
            .documents
            .active()
            .filter(|doc| doc.matches_file_path(&path))
        else {
            return false;
        };
        let Some(popup) = &self.quick_definition else {
            return false;
        };
        let session = &popup.session;
        self.type_info_scene_hints_ready(doc)
            && match scene {
                InsightScene::QuickDefinition => {
                    session.status == Status::Ready
                        && session.shown().is_some()
                        && session.counter().is_none()
                }
                InsightScene::QuickDefinitionMulti => {
                    session.status == Status::Ready
                        && session.shown().is_some()
                        && session.counter().as_deref() == Some("1 of 2")
                }
                InsightScene::QuickDefinitionEmpty => session.status == Status::Empty,
                _ => false,
            }
    }
}

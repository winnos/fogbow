//! Edit-assist captures use the shared project fixture and in-memory clipboard history.
use crate::{
    clipboard_history,
    foundation::Foundation,
    state::{
        intention_bulb::Target, move_symbol::PathError, scenes::AssistScene,
        word_expansion::Direction,
    },
};
use gpui::{Context, EntityInputHandler, KeyDownEvent, Keystroke, Window};
use std::{path::Path, sync::Arc};
use tempest_lsp::code_action::Action;

const WORDS: &str = "src/edit-assist/words.ts";
pub(crate) const SHAPES: &str = "src/edit-assist/shapes.ts";
const GEOMETRY: &str = "src/edit-assist/geometry.ts";
const MARK: &str = "tiế";
const PREFIXES: [&str; 3] = ["// azi\n", "// tra\n", "// con\n"];
const EXPANDED: [&str; 3] = [
    "// azimuthBearing\n",
    "// transectWidth\n",
    "// contourBand\n",
];
const HISTORY: [&str; 7] = [
    "const measurement = { unit: \"mm\", precision: 2 };",
    "type Surface = { width: number; height: number };",
    "const circleArea = Math.PI * radius ** 2;",
    "return samples.map(({ width, height }) => width * height);",
    "const inset = 12;",
    "const worktop = { width: 120, height: 60 };",
    "function area(width: number, height: number) {\n  return width * height;\n}",
];

pub fn fixture(kind: AssistScene) -> &'static str {
    match kind {
        AssistScene::WordExpansion => WORDS,
        _ => SHAPES,
    }
}

pub(crate) fn move_to_file_action() -> Action {
    Action {
        kind: Some("refactor.move.file".into()),
        title: "Move to file".into(),
        preferred: false,
        edit: None,
        command: None,
        raw: Arc::new(serde_json::Value::Null),
    }
}

impl Foundation {
    pub fn arrange_assist_scene(
        &mut self,
        kind: AssistScene,
        root: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = root.join(fixture(kind));
        let Some(doc) = self
            .documents
            .active()
            .filter(|doc| doc.matches_file_path(&path))
        else {
            self.open_document(path, cx);
            return;
        };
        if !self.input.bounds.is_some_and(|(id, _)| id == doc.id)
            || !self.active_syntax_ready()
            || self.assist_scene_ready(kind)
        {
            return;
        }
        match kind {
            AssistScene::WordExpansion => self.arrange_word_expansion_scene(window, cx),
            AssistScene::History
            | AssistScene::HistoryMulti
            | AssistScene::HistoryTelex
            | AssistScene::HistoryEmpty
            | AssistScene::HistoryNoMatch => self.arrange_paste_history_scene(kind, window, cx),
            AssistScene::Chooser
            | AssistScene::ChooserTelex
            | AssistScene::ChooserConflict
            | AssistScene::ChooserNewFile => self.arrange_move_chooser_scene(kind, window, cx),
        }
    }

    fn arrange_word_expansion_scene(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.document_scene_ready {
            return;
        }
        let doc = self.documents.active().unwrap();
        let Some(buffer) = &doc.buffer else { return };
        let text = buffer.serialize();
        let [Some(first), Some(second), Some(third)] =
            PREFIXES.map(|prefix| text.find(prefix).map(|start| start + prefix.len() - 1))
        else {
            return;
        };
        self.focus_editor(window, cx);
        self.select_at(third, false, false, cx);
        self.alt_select_at(second, cx);
        self.alt_select_at(first, cx);
        self.expand_word(Direction::Forward, cx);
        self.expand_word(Direction::Forward, cx);
        self.document_scene_ready = true;
        self.hold_scene_caret(cx);
    }

    fn arrange_paste_history_scene(
        &mut self,
        kind: AssistScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.paste_history().is_none() {
            self.focus_editor(window, cx);
            let entries = if kind == AssistScene::HistoryEmpty {
                &[][..]
            } else {
                &HISTORY[..]
            };
            clipboard_history::seed_scene(entries, cx);
            self.open_paste_history(window, cx);
            match kind {
                AssistScene::HistoryMulti => {
                    let event = KeyDownEvent {
                        keystroke: Keystroke::parse("shift-down").unwrap(),
                        is_held: false,
                        prefer_character_input: false,
                    };
                    for _ in 0..2 {
                        self.paste_history_key(&event, window, cx);
                    }
                }
                AssistScene::HistoryTelex => self.replace_text_in_range(None, "area", window, cx),
                AssistScene::HistoryNoMatch => {
                    self.replace_text_in_range(None, "azimuth", window, cx)
                }
                _ => {}
            }
        }
        if kind == AssistScene::HistoryTelex
            && self.input_composition().is_none()
            && self
                .paste_history()
                .is_some_and(|session| session.shown.len() == 2)
        {
            self.mark_assist_filter(window, cx);
        }
        self.hold_scene_caret(cx);
    }

    fn arrange_move_chooser_scene(
        &mut self,
        kind: AssistScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.move_symbol().is_none() {
            let doc = self.documents.active().unwrap();
            let Some((key, buffer)) = doc.key().cloned().zip(doc.buffer.as_ref()) else {
                return;
            };
            let Some(caret) = buffer.serialize().find("area") else {
                return;
            };
            self.focus_editor(window, cx);
            self.select_at(caret, false, false, cx);
            let doc = self.documents.active().unwrap();
            let target = Target {
                epoch: self.lsp_epoch,
                generation: 0,
                document: doc.id,
                version: doc.version,
                key,
                selection: doc.selections.selections[0],
            };
            self.open_move_symbol(target, move_to_file_action(), window, cx);
            let query = match kind {
                AssistScene::ChooserConflict => "geometry.ts",
                AssistScene::ChooserNewFile => "",
                _ => "edit-assist",
            };
            self.replace_text_in_range(None, query, window, cx);
        }
        if self.move_symbol().is_some() && self.chooser_has_geometry() {
            match kind {
                AssistScene::ChooserTelex if self.input_composition().is_none() => {
                    self.mark_assist_filter(window, cx);
                }
                AssistScene::ChooserConflict | AssistScene::ChooserNewFile => {
                    self.arrange_move_symbol_scene_error(
                        Path::new(GEOMETRY),
                        kind == AssistScene::ChooserNewFile,
                        window,
                        cx,
                    );
                }
                _ => {}
            }
        }
        self.hold_scene_caret(cx);
    }

    fn chooser_has_geometry(&self) -> bool {
        self.popup.as_ref().is_some_and(|popup| {
            let state = &popup.state;
            self.line_input
                .as_ref()
                .is_some_and(|input| state.query() == input.buffer.serialize())
                && state
                    .filtered
                    .iter()
                    .any(|hit| state.items[hit.index].text == GEOMETRY)
        })
    }

    fn mark_assist_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.line_bounds = None;
        self.replace_and_mark_text_in_range(None, MARK, None, window, cx);
    }

    pub fn assist_scene_ready(&self, kind: AssistScene) -> bool {
        let Some(doc) = self
            .documents
            .active()
            .filter(|doc| doc.path.ends_with(fixture(kind)))
        else {
            return false;
        };
        if kind == AssistScene::WordExpansion {
            return self.document_scene_ready
                && self.active_syntax_ready()
                && self.word_expansion.is_some()
                && self.popup.is_none()
                && doc.selections.selections.len() == EXPANDED.len()
                && doc.buffer.as_ref().is_some_and(|buffer| {
                    let mut carets = doc.selections.selections.clone();
                    carets.sort_unstable_by_key(|caret| caret.head);
                    carets.iter().zip(EXPANDED).all(|(caret, expected)| {
                        let line = buffer.byte_to_line(caret.head);
                        caret.is_empty()
                            && caret.head == buffer.line_to_byte(line) + expected.len() - 1
                            && buffer
                                .line(line)
                                .is_some_and(|text| text.to_string() == expected)
                    })
                });
        }
        if self.input.line_bounds.is_none() {
            return false;
        }
        let marked = self
            .input_composition()
            .is_some_and(|mark| mark.text == MARK);
        if let Some(session) = self.paste_history() {
            let picks = session.picks.picked(&session.shown).count();
            return match kind {
                AssistScene::History => {
                    session.shown.len() == HISTORY.len()
                        && picks == 1
                        && session.preview.line_count() == 3
                }
                AssistScene::HistoryMulti => {
                    session.shown.len() == HISTORY.len()
                        && picks == 3
                        && session.preview.line_count() == 5
                }
                AssistScene::HistoryTelex => session.shown.len() == 2 && marked,
                AssistScene::HistoryEmpty | AssistScene::HistoryNoMatch => session.shown.is_empty(),
                _ => false,
            };
        }
        let Some(session) = self.move_symbol() else {
            return false;
        };
        match kind {
            AssistScene::Chooser => self.chooser_has_geometry(),
            AssistScene::ChooserTelex => self.chooser_has_geometry() && marked,
            AssistScene::ChooserConflict => {
                self.chooser_has_geometry()
                    && session.message.as_deref()
                        == Some("area is already declared in src/edit-assist/geometry.ts")
            }
            AssistScene::ChooserNewFile => {
                session.path_mode
                    && session.message.as_deref() == Some(PathError::Exists.to_string().as_str())
            }
            _ => false,
        }
    }
}

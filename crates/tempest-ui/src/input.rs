//! Editor commands share the document transaction boundary and action identities.
use crate::{
    foundation::Foundation,
    state::{
        actions::ActionId,
        documents::{DocumentEdit, DocumentId},
        input::CaretBlink,
    },
    theme_adapter::ThemeAdapter,
};
use gpui::*;
use std::time::{Duration, Instant};
use tempest_text::{
    EditCommand, EditKind, Movement, Selection, SelectionSet, edit_transaction, move_selection,
    select_all, word_range_at_offset,
};

pub(crate) struct EditorInput {
    pub(crate) epoch: Instant,
    blink: CaretBlink,
    timer: Option<Task<()>>,
    pub drag: Option<DocumentId>,
    pub key_started: Option<f64>,
    pub goal: Option<usize>,
    pub composition: Option<crate::state::input::Composition>,
    pub composition_generation: u64,
    pub bounds: Option<(DocumentId, Bounds<Pixels>)>,
}
impl Default for EditorInput {
    fn default() -> Self {
        Self {
            epoch: Instant::now(),
            blink: Default::default(),
            timer: None,
            drag: None,
            key_started: None,
            goal: None,
            composition: None,
            composition_generation: 0,
            bounds: None,
        }
    }
}
impl Foundation {
    pub(crate) fn input_started(&self) -> f64 {
        self.input
            .key_started
            .unwrap_or_else(crate::measurement::now)
    }
    pub(crate) fn record_edit(&self, start: f64) {
        if let Some(doc) = self.documents.active() {
            crate::measurement::record(|m| {
                m.edited(
                    start,
                    (doc.id, doc.version, self.input.composition_generation),
                )
            });
        }
    }
    pub(crate) fn input_now(&self) -> Duration {
        self.input.epoch.elapsed()
    }
    pub(crate) fn break_edit_run(&mut self) {
        self.navigation.invalidate();
        self.commit_composition();
        if let Some(doc) = self
            .documents
            .active
            .and_then(|id| self.documents.get_mut(id))
        {
            doc.history.break_group();
        }
        self.input.goal = None;
        self.input.drag = None;
    }
    pub(crate) fn reset_caret(&mut self, cx: &mut Context<Self>) {
        self.navigation.invalidate();
        self.input.blink.reset(self.input.epoch.elapsed());
        let motion = &cx.global::<ThemeAdapter>().scales.motion;
        let pause = Duration::from_secs_f32(motion.caret_blink_after_ms / 1000.);
        let period = Duration::from_secs_f32(motion.caret_blink_period_ms / 1000.);
        self.input.timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(pause).await;
            loop {
                if this
                    .update(cx, |this, cx| {
                        if !this.editor_focused() {
                            return false;
                        }
                        cx.notify();
                        true
                    })
                    .ok()
                    != Some(true)
                {
                    break;
                }
                cx.background_executor().timer(period / 2).await;
            }
        }));
        cx.notify();
    }
    pub(crate) fn caret_visible(&self, cx: &App) -> bool {
        let motion = &cx.global::<ThemeAdapter>().scales.motion;
        self.document_scene_ready
            || self.input.blink.visible(
                self.input.epoch.elapsed(),
                Duration::from_secs_f32(motion.caret_blink_after_ms / 1000.),
                Duration::from_secs_f32(motion.caret_blink_period_ms / 1000.),
            )
    }
    pub(crate) fn edit(
        &mut self,
        command: EditCommand<'_>,
        kind: EditKind,
        cx: &mut Context<Self>,
    ) {
        let start = self.input_started();
        let now = self.input.epoch.elapsed();
        let mut changed = false;
        if let Some(doc) = self
            .documents
            .active
            .and_then(|id| self.documents.get_mut(id))
            && let Some(buffer) = &doc.buffer
            && let Ok(tx) = edit_transaction(buffer, doc.selections.selections[0], command)
        {
            changed = doc
                .apply(&tx, kind, now)
                .is_ok_and(|records| records.iter().any(|r| !r.edits.is_empty()));
            doc.viewport.borrow_mut().reveal_caret = true;
        }
        if changed {
            self.record_edit(start);
        }
        self.input.goal = None;
        self.reset_caret(cx);
    }
    pub fn select_at(&mut self, byte: usize, extend: bool, word: bool, cx: &mut Context<Self>) {
        if let Some(doc) = self
            .documents
            .active
            .and_then(|id| self.documents.get_mut(id))
        {
            let selection = if word {
                let Some(range) = doc
                    .buffer
                    .as_ref()
                    .and_then(|b| word_range_at_offset(b, byte).ok())
                else {
                    return;
                };
                Selection {
                    anchor: range.start,
                    head: range.end,
                }
            } else {
                Selection {
                    anchor: if extend {
                        doc.selections.selections[0].anchor
                    } else {
                        byte
                    },
                    head: byte,
                }
            };
            doc.selections = SelectionSet {
                selections: vec![selection],
            };
            doc.history.break_group();
            doc.viewport.borrow_mut().reveal_caret = true;
        }
        self.input.goal = None;
        self.reset_caret(cx);
    }
    pub(crate) fn editor_action(&mut self, id: ActionId, cx: &mut Context<Self>) {
        if self.dialog.is_some() || self.menu.is_some() {
            return;
        }
        let start = self.input_started();
        let mut replayed = false;
        let context = self.action_context();
        if !id.spec().enabled(&context, true) {
            return;
        }
        self.tooltips.hide_on_input();
        if self.composition().is_some() {
            if id == ActionId::Undo {
                self.clear_composition();
                self.record_edit(start);
                self.reset_caret(cx);
                return;
            }
            self.commit_composition();
        }
        match id {
            ActionId::Paste => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    self.edit(EditCommand::Insert(&text), EditKind::Isolated, cx);
                }
            }
            ActionId::Copy | ActionId::Cut => {
                let text = self
                    .documents
                    .active()
                    .and_then(|doc| {
                        doc.buffer
                            .as_ref()
                            .and_then(|b| b.slice(doc.selections.selections[0].range()).ok())
                    })
                    .map(|s| s.to_string());
                if let Some(text) = text {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
                if id == ActionId::Cut {
                    self.edit(EditCommand::Insert(""), EditKind::Isolated, cx);
                }
            }
            ActionId::Undo | ActionId::Redo => {
                if let Some(doc) = self
                    .documents
                    .active
                    .and_then(|id| self.documents.get_mut(id))
                {
                    let edit = if id == ActionId::Redo {
                        DocumentEdit::Redo
                    } else {
                        DocumentEdit::Undo
                    };
                    replayed = doc
                        .apply(edit, EditKind::Isolated, self.input.epoch.elapsed())
                        .is_ok_and(|records| !records.is_empty());
                    doc.viewport.borrow_mut().reveal_caret = true;
                }
            }
            ActionId::SelectAll => {
                if let Some(doc) = self
                    .documents
                    .active
                    .and_then(|id| self.documents.get_mut(id))
                    && let Some(buffer) = &doc.buffer
                {
                    doc.selections = SelectionSet {
                        selections: vec![select_all(buffer)],
                    };
                    doc.history.break_group();
                }
            }
            _ => return,
        }
        if replayed {
            self.record_edit(start);
        }
        self.input.goal = None;
        self.reset_caret(cx);
    }
    pub(crate) fn editor_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        if !self.editor_focused() {
            return;
        }
        if self.composition().is_some()
            && !event.keystroke.modifiers.platform
            && !event.keystroke.modifiers.control
        {
            return;
        }
        self.commit_composition();
        let k = &event.keystroke;
        let m = k.modifiers;
        let movement = match (k.key.as_str(), m.platform, m.alt) {
            ("left", true, _) | ("home", false, false) => Some(Movement::LineStart),
            ("right", true, _) | ("end", false, false) => Some(Movement::LineEnd),
            ("up", true, _) => Some(Movement::DocumentStart),
            ("down", true, _) => Some(Movement::DocumentEnd),
            ("left", false, true) => Some(Movement::WordLeft),
            ("right", false, true) => Some(Movement::WordRight),
            ("left", false, false) => Some(Movement::Left),
            ("right", false, false) => Some(Movement::Right),
            ("up", false, false) => Some(Movement::Up),
            ("down", false, false) => Some(Movement::Down),
            _ => None,
        };
        if let Some(movement) = movement.filter(|_| !m.control) {
            if let Some(doc) = self
                .documents
                .active
                .and_then(|id| self.documents.get_mut(id))
                && let Some(buffer) = &doc.buffer
                && let Ok(moved) = move_selection(
                    buffer,
                    doc.selections.selections[0],
                    movement,
                    m.shift,
                    self.input.goal,
                )
            {
                doc.selections = SelectionSet {
                    selections: vec![moved.selection],
                };
                self.input.goal = moved.goal_column;
                doc.history.break_group();
                doc.viewport.borrow_mut().reveal_caret = true;
            }
            self.reset_caret(cx);
            cx.stop_propagation();
            return;
        }
        if m.control {
            return;
        }
        let command = match (k.key.as_str(), m.platform, m.alt) {
            ("backspace", true, _) => Some(EditCommand::DeleteToLineStart),
            ("backspace", false, true) => Some(EditCommand::DeleteWordLeft),
            ("backspace", false, false) => Some(EditCommand::Backspace),
            ("delete", false, false) => Some(EditCommand::Delete),
            ("enter", false, false) => Some(EditCommand::Newline),
            ("tab", false, false) => Some(EditCommand::Insert("\t")),
            _ => None,
        };
        if let Some(command) = command {
            self.edit(command, EditKind::Typing, cx);
            cx.stop_propagation();
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;

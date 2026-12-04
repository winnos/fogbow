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
    EditCommand, EditKind, Movement, Selection, SelectionSet, edit_selections, select_all,
    word_range_at_offset_with_humps,
};

pub(crate) struct EditorInput {
    pub(crate) epoch: Instant,
    executor_epoch: Instant,
    blink: CaretBlink,
    #[cfg(test)]
    pub(crate) caret_clock: Option<Duration>,
    timer: Option<Task<()>>,
    pub drag: Option<DocumentId>,
    pub drag_additive: bool,
    pub selection_cap: Option<(DocumentId, u64, SelectionSet)>,
    pub key_started: Option<f64>,
    pub goal: Option<Vec<Option<usize>>>,
    pub composition: Option<crate::state::input::Composition>,
    pub composition_generation: u64,
    pub bounds: Option<(DocumentId, Bounds<Pixels>)>,
    pub line_bounds: Option<Bounds<Pixels>>,
    pub column_drag: Option<crate::editor::column::ColumnDrag>,
    pub wrap_navigation: Option<(
        DocumentId,
        crate::state::editor_groups::GroupId,
        u64,
        crate::state::wrap::Navigation,
    )>,
}
impl EditorInput {
    pub(crate) fn new(executor_epoch: Instant) -> Self {
        Self {
            epoch: Instant::now(),
            executor_epoch,
            blink: Default::default(),
            #[cfg(test)]
            caret_clock: None,
            timer: None,
            drag: None,
            drag_additive: false,
            selection_cap: None,
            key_started: None,
            goal: None,
            composition: None,
            composition_generation: 0,
            bounds: None,
            line_bounds: None,
            column_drag: None,
            wrap_navigation: None,
        }
    }
}
impl Foundation {
    #[cfg(test)]
    pub(crate) fn freeze_caret_blink_off(&mut self, cx: &App) {
        let motion = &cx.global::<ThemeAdapter>().scales.motion;
        let now = self.executor_now(cx);
        self.input.blink.reset(now);
        self.input.caret_clock = Some(
            now + Duration::from_secs_f32(
                (motion.caret_blink_after_ms + motion.caret_blink_period_ms / 4.) / 1000.,
            ),
        );
    }
    pub(crate) fn executor_now(&self, cx: &App) -> Duration {
        cx.background_executor()
            .now()
            .duration_since(self.input.executor_epoch)
    }
    fn caret_now(&self, cx: &App) -> Duration {
        #[cfg(test)]
        if let Some(now) = self.input.caret_clock {
            return now;
        }
        self.executor_now(cx)
    }
    pub(crate) fn input_started(&self) -> f64 {
        self.input
            .key_started
            .unwrap_or_else(crate::measurement::now)
    }
    pub(crate) fn record_edit(&self, start: f64) {
        if let Some(target) = self.line_measurement_target() {
            crate::measurement::record(|m| m.edited(start, target));
        } else if let Some(doc) = self.documents.active() {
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
        if let Some(doc) = self
            .documents
            .active
            .and_then(|id| self.documents.get_mut(id))
        {
            doc.pairs.observe(&doc.selections);
            doc.sync_tag_edit();
        }
        self.navigation.invalidate();
        if self.occurrences.is_some() && self.occurrence_session().is_none() {
            self.occurrences = None;
        }
        if self
            .input
            .selection_cap
            .as_ref()
            .is_some_and(|(id, version, selections)| {
                self.documents.active().is_none_or(|doc| {
                    doc.id != *id || doc.version != *version || doc.selections != *selections
                })
            })
        {
            self.input.selection_cap = None;
        }
        self.input.blink.reset(self.caret_now(cx));
        let motion = &cx.global::<ThemeAdapter>().scales.motion;
        let pause = Duration::from_secs_f32(motion.caret_blink_after_ms / 1000.);
        let period = Duration::from_secs_f32(motion.caret_blink_period_ms / 1000.);
        self.input.timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(pause).await;
            loop {
                if this
                    .update(cx, |this, cx| {
                        if this.text_target().is_none() && !this.editor_focused() {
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
        (self.document_scene_ready && (self.text_target().is_none() || self.find_focused()))
            || self.input.blink.visible(
                self.caret_now(cx),
                Duration::from_secs_f32(motion.caret_blink_after_ms / 1000.),
                Duration::from_secs_f32(motion.caret_blink_period_ms / 1000.),
            )
    }

    pub(crate) fn hold_scene_caret(&mut self, cx: &App) {
        self.input.timer = None;
        self.input.blink.reset(self.caret_now(cx));
    }

    pub(crate) fn scene_caret_held(&self) -> bool {
        self.input.timer.is_none()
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
        if let Some(input) = self.text_target_mut() {
            changed = input.edit(command, kind, now);
        } else if !self.active_refactor_document_busy()
            && let Some(doc) = self
                .documents
                .active
                .and_then(|id| self.documents.get_mut(id))
            && let Some(buffer) = &doc.buffer
            && let Ok(tx) = edit_selections(buffer, &doc.selections, command)
        {
            changed = doc
                .apply_tag_edit(&tx, kind, now)
                .is_ok_and(|records| records.iter().any(|r| !r.edits.is_empty()));
            doc.viewport.borrow_mut().reveal_caret = true;
        }
        if changed {
            self.record_edit(start);
        }
        self.input.goal = None;
        self.reset_caret(cx);
    }
    pub(crate) fn apply_editor_transaction(
        &mut self,
        tx: tempest_text::Transaction,
        kind: EditKind,
        cx: &mut Context<Self>,
    ) {
        let start = self.input_started();
        if !self.active_refactor_document_busy()
            && let Some(doc) = self
                .documents
                .active
                .and_then(|id| self.documents.get_mut(id))
        {
            let changed = doc
                .apply_tag_edit(&tx, kind, self.input.epoch.elapsed())
                .is_ok_and(|records| records.iter().any(|r| !r.edits.is_empty()));
            doc.viewport.borrow_mut().reveal_caret = true;
            if changed {
                self.record_edit(start);
            }
        }
        self.input.goal = None;
        self.reset_caret(cx);
    }
    pub(crate) fn paste_item(&mut self, item: ClipboardItem, cx: &mut Context<Self>) {
        self.paste_item_with(item, true, cx);
    }
    pub(crate) fn paste_item_with(
        &mut self,
        item: ClipboardItem,
        smart: bool,
        cx: &mut Context<Self>,
    ) {
        crate::clipboard_history::sync(cx);
        let Some(text) = item.text() else {
            return;
        };
        if let Some(input) = self.text_target() {
            if matches!(
                self.owned_popup(),
                Some(crate::owned_popup::Owned::PutLabel)
            ) && text.contains(['\r', '\n'])
            {
                return;
            }
            let text = if input.multiline {
                text.replace("\r\n", "\n").replace('\r', "\n")
            } else {
                crate::state::line_input::pasted_text(&text)
            };
            self.edit(EditCommand::Insert(&text), EditKind::Isolated, cx);
        } else if self.column_paste(&text, item.metadata().map(String::as_str), cx) {
        } else if let Some(tx) = self.documents.active().and_then(|doc| {
            let buffer = doc.buffer.as_ref()?;
            let style = doc.indentation(&self.settings);
            use crate::state::smart_paste;
            let max_growth =
                smart_paste::MAX_INDENT_GROWTH / doc.selections.selections.len().max(1);
            let blank_search = smart_paste::BlankLineSearch::default();
            let adjust: &crate::state::clipboard::PasteAdjuster<'_> = &|landing, text| {
                smart_paste::adjust_with_search(
                    buffer,
                    landing,
                    text,
                    &style,
                    max_growth,
                    &blank_search,
                )
            };
            crate::state::clipboard::paste_with(
                buffer,
                &doc.selections,
                &text,
                item.metadata().map(String::as_str),
                smart.then_some(adjust),
            )
            .ok()
        }) {
            self.apply_editor_transaction(tx, EditKind::Isolated, cx);
        }
    }
    pub fn select_at(&mut self, byte: usize, extend: bool, word: bool, cx: &mut Context<Self>) {
        self.flush_pending_syntax(cx);
        if let Some(doc) = self
            .documents
            .active
            .and_then(|id| self.documents.get_mut(id))
        {
            let selection = if word {
                let Some(range) = doc.buffer.as_ref().and_then(|b| {
                    word_range_at_offset_with_humps(b, byte, self.settings.camel_humps).ok()
                }) else {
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
            if self.input.drag_additive && extend {
                doc.selections.selections[0] = selection;
                doc.selections.normalize();
            } else {
                doc.selections = SelectionSet {
                    selections: vec![selection],
                };
            }
            doc.history.break_group();
            doc.viewport.borrow_mut().reveal_caret = true;
        }
        self.input.goal = None;
        self.reset_caret(cx);
    }
    pub(crate) fn alt_select_at(&mut self, byte: usize, cx: &mut Context<Self>) -> bool {
        self.flush_pending_syntax(cx);
        self.commit_composition();
        let mut added = false;
        let mut capped = false;
        if let Some(doc) = self
            .documents
            .active
            .and_then(|id| self.documents.get_mut(id))
        {
            if let Some(index) = doc
                .selections
                .selections
                .iter()
                .position(|s| s.is_empty() && s.head == byte)
            {
                doc.selections.remove(index);
            } else {
                added = doc.selections.add_primary(Selection::caret(byte));
                capped = !added;
            }
            doc.history.break_group();
            doc.viewport.borrow_mut().reveal_caret = true;
        }
        self.input.goal = None;
        self.reset_caret(cx);
        if capped {
            self.note_selection_cap();
        }
        added
    }
    pub(crate) fn note_selection_cap(&mut self) {
        self.input.selection_cap = self
            .documents
            .active()
            .map(|doc| (doc.id, doc.version, doc.selections.clone()));
    }
    pub(crate) fn editor_action(&mut self, id: ActionId, cx: &mut Context<Self>) {
        self.flush_pending_syntax(cx);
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
        if self.text_target().is_some() {
            self.line_input_action(id, cx);
            return;
        }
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
                if let Some(item) = cx.read_from_clipboard() {
                    self.paste_item(item, cx);
                }
            }
            ActionId::Copy | ActionId::Cut => {
                let copied = self.documents.active().and_then(|doc| {
                    let buffer = doc.buffer.as_ref()?;
                    let unit = |row| doc.folds.unit(row);
                    crate::state::clipboard::copy_with(buffer, &doc.selections, Some(&unit)).ok()
                });
                if let Some((text, metadata, tx)) = copied {
                    crate::clipboard_history::write(
                        match metadata {
                            Some(metadata) => {
                                ClipboardItem::new_string_with_metadata(text, metadata)
                            }
                            None => ClipboardItem::new_string(text),
                        },
                        cx,
                    );
                    if id == ActionId::Cut {
                        self.apply_editor_transaction(tx, EditKind::Isolated, cx);
                    }
                }
            }
            ActionId::Undo | ActionId::Redo => {
                if self.workspace_history_action(id, cx) {
                    return;
                }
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

    pub(crate) fn line_input_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let key = &event.keystroke;
        let multiline = self.text_target().is_some_and(|input| input.multiline);
        if matches!(
            key.key.as_str(),
            "pageup" | "pagedown" | "enter" | "escape" | "tab"
        ) || !multiline && matches!(key.key.as_str(), "up" | "down")
        {
            return true;
        }
        if !matches!(
            key.key.as_str(),
            "backspace" | "delete" | "left" | "right" | "home" | "end" | "up" | "down"
        ) {
            return false;
        }
        self.commit_composition();
        if !key.modifiers.control {
            if let Some(movement) = key_movement(key) {
                self.text_target_mut()
                    .unwrap()
                    .move_caret(movement, key.modifiers.shift);
                self.reset_caret(cx);
            } else if let Some(command) = key_command(key) {
                self.edit(command, EditKind::Typing, cx);
            }
        }
        true
    }
    fn line_input_action(&mut self, id: ActionId, cx: &mut Context<Self>) {
        let start = self.input_started();
        if self.text_target().unwrap().composition().is_some() {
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
                if let Some(item) = cx.read_from_clipboard() {
                    self.paste_item(item, cx);
                }
            }
            ActionId::Copy | ActionId::Cut => {
                let input = self.text_target().unwrap();
                let text = input
                    .buffer
                    .slice(input.selections.selections[0].range())
                    .unwrap()
                    .to_string();
                crate::clipboard_history::write(ClipboardItem::new_string(text), cx);
                if id == ActionId::Cut {
                    self.edit(EditCommand::Insert(""), EditKind::Isolated, cx);
                }
            }
            ActionId::Undo | ActionId::Redo => {
                if self.text_target_mut().unwrap().replay(id == ActionId::Redo) {
                    self.record_edit(start);
                }
            }
            ActionId::SelectAll => {
                let input = self.text_target_mut().unwrap();
                input.selections = SelectionSet {
                    selections: vec![select_all(&input.buffer)],
                };
                input.history.break_group();
            }
            _ => return,
        }
        self.reset_caret(cx);
    }
}

#[cfg(test)]
pub(crate) mod tests;

#[cfg(test)]
#[path = "indentation_tests.rs"]
mod indentation_tests;

fn key_movement(k: &Keystroke) -> Option<Movement> {
    let m = k.modifiers;
    match (k.key.as_str(), m.platform, m.alt) {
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
    }
}

fn key_command(k: &Keystroke) -> Option<EditCommand<'static>> {
    let m = k.modifiers;
    match (k.key.as_str(), m.platform, m.alt) {
        ("backspace", true, _) => Some(EditCommand::DeleteToLineStart),
        ("backspace", false, true) => Some(EditCommand::DeleteWordLeft),
        ("backspace", false, false) => Some(EditCommand::Backspace),
        ("delete", false, false) => Some(EditCommand::Delete),
        ("enter", false, false) => Some(EditCommand::Newline),
        ("tab", false, false) => Some(EditCommand::Insert("\t")),
        _ => None,
    }
}

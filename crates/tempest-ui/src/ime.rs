//! Native text services use global UTF-16 ranges over a provisional view snapshot.
use crate::foundation::Foundation;
use crate::state::input::Composition;
use gpui::{
    Bounds, ClipboardItem, Context, EntityInputHandler, KeyDownEvent, KeyUpEvent, Pixels, Point,
    TextInputConfiguration, UTF16Selection, Window,
};
use std::{fmt, ops::Range, sync::OnceLock};
use tempest_text::{Buffer, EditCommand, EditKind, SelectionSet};

pub(crate) fn logging() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var("TEMPEST_INPUT_LOG").as_deref() == Ok("1"))
}
fn log(args: fmt::Arguments<'_>) {
    if logging() {
        eprintln!("tempest-input {args}");
    }
}
pub(crate) fn key_down(event: &KeyDownEvent) {
    log(format_args!("key_down {event:?}"));
}
pub(crate) fn key_up(event: &KeyUpEvent) {
    log(format_args!("key_up {event:?}"));
}
impl Foundation {
    pub(crate) fn composition(&self) -> Option<&Composition> {
        let doc = self.documents.active()?;
        self.input.composition.as_ref().filter(|c| c.matches(doc))
    }
    pub(crate) fn visible_snapshot(&self) -> Option<(Buffer, SelectionSet)> {
        let doc = self.documents.active()?;
        let buffer = doc.buffer.as_ref()?;
        Some(
            self.composition()
                .map(|c| c.preview(buffer))
                .unwrap_or_else(|| (buffer.snapshot(), doc.selections.clone())),
        )
    }
    pub(crate) fn clear_composition(&mut self) {
        self.input.composition = None;
        self.input.composition_generation += 1;
    }
    pub(crate) fn commit_composition(&mut self) {
        let start = self.input_started();
        let mut changed = false;
        let now = self.input_now();
        if let Some(composition) = self.input.composition.take() {
            self.input.composition_generation += 1;
            if let Some(doc) = self
                .documents
                .active
                .and_then(|id| self.documents.get_mut(id))
                && composition.matches(doc)
            {
                changed = doc
                    .apply(&composition.transaction(), EditKind::Isolated, now)
                    .is_ok_and(|records| records.iter().any(|r| !r.edits.is_empty()));
                doc.viewport.borrow_mut().reveal_caret = true;
            }
        }
        if changed {
            self.record_edit(start);
        }
    }
}
impl EntityInputHandler for Foundation {
    fn accepts_text_input(&self, _: &mut Window, _: &mut Context<Self>) -> bool {
        log(format_args!("accepts_text_input"));
        self.editor_focused()
            && self
                .documents
                .active()
                .is_some_and(|d| d.buffer.is_some() && d.read_only_reason.is_none())
    }
    fn text_input_configuration(
        &mut self,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> TextInputConfiguration {
        log(format_args!("text_input_configuration"));
        TextInputConfiguration::default()
    }
    fn text_input_editable_range(
        &mut self,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        log(format_args!("text_input_editable_range"));
        let (buffer, _) = self.visible_snapshot()?;
        Some(0..buffer.byte_to_utf16_offset(buffer.len_bytes()))
    }
    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        log(format_args!("text_length_utf16"));
        let (buffer, _) = self.visible_snapshot()?;
        Some(buffer.byte_to_utf16_offset(buffer.len_bytes()))
    }
    fn set_selected_text_range(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        log(format_args!("set_selected_text_range {range:?}"));
        self.commit_composition();
        if let Some(doc) = self
            .documents
            .active
            .and_then(|id| self.documents.get_mut(id))
            && let Some(buffer) = &doc.buffer
        {
            doc.selections = SelectionSet {
                selections: vec![tempest_text::Selection {
                    anchor: buffer.utf16_offset_to_byte(range.start),
                    head: buffer.utf16_offset_to_byte(range.end),
                }],
            };
            doc.history.break_group();
            doc.viewport.borrow_mut().reveal_caret = true;
        }
        self.input.goal = None;
        self.reset_caret(cx);
    }
    fn selection_bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        log(format_args!("selection_bounds_for_range {range:?}"));
        self.input_range_bounds(range, bounds, window, cx)
            .into_iter()
            .collect()
    }
    fn paste(&mut self, item: ClipboardItem, window: &mut Window, cx: &mut Context<Self>) {
        log(format_args!("paste"));
        if self.editor_focused()
            && let Some(text) = item.text()
        {
            self.commit_composition();
            self.edit(EditCommand::Insert(&text), EditKind::Isolated, cx);
            window.notify_text_input_changed(&self.focus_handle);
        }
    }
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        log(format_args!("text_for_range {range:?}"));
        let (buffer, _) = self.visible_snapshot()?;
        let bytes =
            buffer.utf16_offset_to_byte(range.start)..buffer.utf16_offset_to_byte(range.end);
        *adjusted =
            Some(buffer.byte_to_utf16_offset(bytes.start)..buffer.byte_to_utf16_offset(bytes.end));
        buffer.slice(bytes).ok().map(|s| s.to_string())
    }
    fn selected_text_range(
        &mut self,
        ignore_disabled: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        log(format_args!(
            "selected_text_range ignore_disabled={ignore_disabled}"
        ));
        let doc = self.documents.active()?;
        if !ignore_disabled && doc.read_only_reason.is_some() {
            return None;
        }
        let (buffer, selections) = self.visible_snapshot()?;
        let selection = selections.selections[0];
        Some(UTF16Selection {
            range: buffer.byte_to_utf16_offset(selection.range().start)
                ..buffer.byte_to_utf16_offset(selection.range().end),
            reversed: selection.head < selection.anchor,
        })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        log(format_args!("marked_text_range"));
        let composition = self.composition()?;
        let (buffer, _) = self.visible_snapshot()?;
        Some(
            buffer.byte_to_utf16_offset(composition.range.start)
                ..buffer.byte_to_utf16_offset(composition.range.start + composition.text.len()),
        )
    }
    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        log(format_args!("unmark_text"));
        self.commit_composition();
        self.input.goal = None;
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.focus_handle);
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let start = self.input_started();
        let mut changed = false;
        if self.input.key_started.is_none() {
            crate::measurement::record(|m| m.input(start));
        }
        log(format_args!(
            "replace_text_in_range range={range:?} text={text:?}"
        ));
        if !self.editor_focused() {
            return;
        }
        let now = self.input_now();
        let previous = self.composition().cloned();
        let Some(doc) = self.documents.active() else {
            return;
        };
        if doc.buffer.is_none() {
            return;
        }
        let replacement = Composition::replace(doc, previous.as_ref(), range, text, None);
        self.clear_composition();
        let kind = if previous.is_some() {
            EditKind::Isolated
        } else {
            EditKind::Typing
        };
        if let Some(doc) = self
            .documents
            .active
            .and_then(|id| self.documents.get_mut(id))
        {
            changed = doc
                .apply(&replacement.transaction(), kind, now)
                .is_ok_and(|records| records.iter().any(|r| !r.edits.is_empty()));
            doc.viewport.borrow_mut().reveal_caret = true;
        }
        if changed {
            self.record_edit(start);
        }
        self.input.goal = None;
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.focus_handle);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let start = self.input_started();
        if self.input.key_started.is_none() {
            crate::measurement::record(|m| m.input(start));
        }
        log(format_args!(
            "replace_and_mark_text_in_range range={range:?} text={text:?} selected={selected:?}"
        ));
        if !self.accepts_text_input(window, cx) {
            return;
        }
        let doc = self.documents.active().unwrap();
        let composition = Composition::replace(doc, self.composition(), range, text, selected);
        self.input.composition = Some(composition);
        self.input.composition_generation += 1;
        self.record_edit(start);
        if let Some(doc) = self.documents.active() {
            doc.viewport.borrow_mut().reveal_caret = true;
        }
        self.input.goal = None;
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.focus_handle);
    }
    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        log(format_args!("bounds_for_range {range:?}"));
        self.input_range_bounds(range, bounds, window, cx)
    }
    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        log(format_args!("character_index_for_point {point:?}"));
        self.input_index_at(point, window, cx)
    }
}

#[cfg(test)]
mod tests;

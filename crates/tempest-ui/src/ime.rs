//! Native text services use global UTF-16 ranges over a provisional view snapshot.
use crate::foundation::Foundation;
use crate::state::input::{Composition, InputIdentity};
use gpui::{
    Bounds, ClipboardItem, Context, EntityInputHandler, KeyDownEvent, KeyUpEvent, Pixels, Point,
    TextInputConfiguration, UTF16Selection, Window,
};
use std::{fmt, ops::Range, sync::OnceLock};
use tempest_text::{Buffer, EditKind, SelectionSet};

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
        self.input.composition.as_ref().filter(|c| {
            c.matches(
                InputIdentity::Document(doc.id),
                doc.version,
                &doc.selections,
            )
        })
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
    pub(crate) fn input_snapshot(&self) -> Option<(Buffer, SelectionSet)> {
        self.text_target()
            .map(|input| input.visible_snapshot())
            .or_else(|| self.visible_snapshot())
    }
    fn input_composition(&self) -> Option<&Composition> {
        if let Some(input) = self.text_target() {
            input.composition()
        } else {
            self.composition()
        }
    }
    fn replacement(
        &self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
    ) -> Option<Composition> {
        if let Some(input) = self.text_target() {
            Some(Composition::replace(
                &input.buffer,
                &input.selections,
                (InputIdentity::LineInput, input.revision),
                input.composition(),
                range,
                text,
                selected,
            ))
        } else {
            let doc = self.documents.active()?;
            Some(Composition::replace(
                doc.buffer.as_ref()?,
                &doc.selections,
                (InputIdentity::Document(doc.id), doc.version),
                self.composition(),
                range,
                text,
                selected,
            ))
        }
    }
    pub(crate) fn clear_composition(&mut self) {
        if let Some(input) = self.text_target_mut() {
            input.composition = None;
        }
        self.input.composition = None;
        self.input.composition_generation += 1;
    }
    pub(crate) fn commit_composition(&mut self) {
        let start = self.input_started();
        let now = self.input_now();
        if let Some(input) = self.text_target_mut() {
            if let Some(composition) = input.composition.take() {
                let changed = composition.matches(
                    InputIdentity::LineInput,
                    input.revision,
                    &input.selections,
                ) && input.apply(&composition.transaction(), EditKind::Isolated, now);
                self.input.composition_generation += 1;
                if changed {
                    self.record_edit(start);
                }
            }
            return;
        }
        self.commit_document_composition();
    }
    pub(crate) fn commit_document_composition(&mut self) {
        let start = self.input_started();
        let now = self.input_now();
        let mut changed = false;
        if let Some(composition) = self.input.composition.take() {
            self.input.composition_generation += 1;
            if let Some(doc) = self
                .documents
                .active
                .and_then(|id| self.documents.get_mut(id))
                && composition.matches(
                    InputIdentity::Document(doc.id),
                    doc.version,
                    &doc.selections,
                )
            {
                let transaction = composition
                    .committed_transaction(doc.buffer.as_ref().expect("composition buffer"), false);
                doc.completion.clear_note();
                changed = doc
                    .apply(&transaction, EditKind::Isolated, now)
                    .is_ok_and(|records| records.iter().any(|r| !r.edits.is_empty()));
                if changed {
                    self.signature
                        .note(&composition.text, doc.selections.selections[0].head);
                }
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
        self.text_target().is_some()
            || (self.editor_focused()
                && self
                    .documents
                    .active()
                    .is_some_and(|d| d.buffer.is_some() && d.read_only_reason.is_none()))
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
        let (buffer, _) = self.input_snapshot()?;
        Some(0..buffer.byte_to_utf16_offset(buffer.len_bytes()))
    }
    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        log(format_args!("text_length_utf16"));
        let (buffer, _) = self.input_snapshot()?;
        Some(buffer.byte_to_utf16_offset(buffer.len_bytes()))
    }
    fn set_selected_text_range(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.flush_pending_syntax(cx);
        log(format_args!("set_selected_text_range {range:?}"));
        self.commit_composition();
        if let Some(input) = self.text_target_mut() {
            input.selections = SelectionSet {
                selections: vec![tempest_text::Selection {
                    anchor: input.buffer.utf16_offset_to_byte(range.start),
                    head: input.buffer.utf16_offset_to_byte(range.end),
                }],
            };
            input.history.break_group();
            self.reset_caret(cx);
            return;
        }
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
        self.target_range_bounds(range, bounds, window, cx)
            .into_iter()
            .collect()
    }
    fn paste(&mut self, item: ClipboardItem, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_pending_syntax(cx);
        log(format_args!("paste"));
        if self.text_target().is_some() || self.editor_focused() {
            self.commit_composition();
            self.paste_item(item, cx);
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
        let (buffer, _) = self.input_snapshot()?;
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
        if self.text_target().is_none() {
            let doc = self.documents.active()?;
            if !ignore_disabled && doc.read_only_reason.is_some() {
                return None;
            }
        }
        let (buffer, selections) = self.input_snapshot()?;
        let selection = selections.selections[0];
        Some(UTF16Selection {
            range: buffer.byte_to_utf16_offset(selection.range().start)
                ..buffer.byte_to_utf16_offset(selection.range().end),
            reversed: selection.head < selection.anchor,
        })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        log(format_args!("marked_text_range"));
        let composition = self.input_composition()?;
        let (buffer, _) = self.input_snapshot()?;
        Some(
            buffer.byte_to_utf16_offset(composition.range.start)
                ..buffer.byte_to_utf16_offset(composition.range.start + composition.text.len()),
        )
    }
    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.drain_pending_accept(cx);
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
        self.flush_pending_syntax(cx);
        let start = self.input_started();
        let mut changed = false;
        if self.input.key_started.is_none() {
            crate::measurement::record(|m| m.input(start));
        }
        log(format_args!(
            "replace_text_in_range range={range:?} text={text:?}"
        ));
        if !self.accepts_text_input(window, cx) {
            return;
        }
        let now = self.input_now();
        if self.text_target().is_some_and(|input| !input.multiline) && text.contains(['\r', '\n']) {
            return;
        }
        let had_composition = self.input_composition().is_some();
        let explicit_range = range.is_some() && !had_composition;
        let Some(replacement) = self.replacement(range, text, None) else {
            return;
        };
        self.clear_composition();
        let kind = if had_composition {
            EditKind::Isolated
        } else {
            EditKind::Typing
        };
        if let Some(input) = self.text_target_mut() {
            changed = input.apply(&replacement.transaction(), kind, now);
        } else if let Some(doc) = self
            .documents
            .active
            .and_then(|id| self.documents.get_mut(id))
        {
            let smart = if !had_composition && !explicit_range && text.chars().count() == 1 {
                doc.pairs.typed(
                    doc.buffer.as_ref().expect("input buffer"),
                    &doc.selections,
                    text.chars().next().unwrap(),
                    self.settings.auto_closing_brackets,
                    self.settings.auto_closing_quotes,
                    self.settings.auto_surround,
                )
            } else {
                None
            };
            let (transaction, added) = smart.unwrap_or_else(|| {
                (
                    replacement.committed_transaction(
                        doc.buffer.as_ref().expect("input buffer"),
                        explicit_range,
                    ),
                    Vec::new(),
                )
            });
            let transaction = if self.settings.auto_indent
                && !had_composition
                && !explicit_range
                && text.chars().count() == 1
            {
                crate::state::indent::closing(
                    doc.buffer.as_ref().expect("input buffer"),
                    &doc.selections,
                    text.chars().next().unwrap(),
                    transaction,
                )
            } else {
                transaction
            };
            changed = doc
                .apply(&transaction, kind, now)
                .is_ok_and(|records| records.iter().any(|r| !r.edits.is_empty()));
            if changed {
                self.signature.note(text, doc.selections.selections[0].head);
                doc.completion
                    .note(doc.id, &doc.selections, doc.buffer.as_ref());
            }
            doc.pairs.inserted(&doc.selections, added);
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
        self.flush_pending_syntax(cx);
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
        if self.text_target().is_some_and(|input| !input.multiline) && text.contains(['\r', '\n']) {
            return;
        }
        let Some(composition) = self.replacement(range, text, selected) else {
            return;
        };
        if let Some(input) = self.text_target_mut() {
            input.composition = Some(composition);
        } else {
            self.input.composition = Some(composition);
        }
        self.input.composition_generation += 1;
        self.record_edit(start);
        if self.text_target().is_none()
            && let Some(doc) = self.documents.active()
        {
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
        self.target_range_bounds(range, bounds, window, cx)
    }
    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        log(format_args!("character_index_for_point {point:?}"));
        if self.text_target().is_some() {
            let bounds = self.input.line_bounds?;
            let (buffer, _) = self.input_snapshot()?;
            let shaped = self.shape_line_input(window, cx)?;
            let byte = shaped.closest_index_for_x(point.x - bounds.origin.x);
            Some(buffer.byte_to_utf16_offset(byte))
        } else {
            self.input_index_at(point, window, cx)
        }
    }
}

impl Foundation {
    fn shape_line_input(&self, window: &Window, cx: &gpui::App) -> Option<gpui::ShapedLine> {
        use crate::theme_adapter::{ThemeAdapter, color, length};
        let input = self.text_target()?;
        let text = input.text();
        let a = cx.global::<ThemeAdapter>();
        let run = gpui::TextRun {
            len: text.len(),
            font: gpui::font(a.ui_family()),
            color: color(a.theme.color.text_primary),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        Some(window.text_system().shape_line(
            text.into(),
            length(a.scales.typography.ui_md.size),
            &[run],
            None,
        ))
    }
    fn target_range_bounds(
        &self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &Window,
        cx: &gpui::App,
    ) -> Option<Bounds<Pixels>> {
        if self.text_target().is_none() {
            return self.input_range_bounds(range, bounds, window, cx);
        }
        use crate::theme_adapter::{ThemeAdapter, length};
        let (buffer, _) = self.input_snapshot()?;
        let shaped = self.shape_line_input(window, cx)?;
        let start = shaped.x_for_index(buffer.utf16_offset_to_byte(range.start));
        let end = shaped.x_for_index(buffer.utf16_offset_to_byte(range.end));
        let s = &cx.global::<ThemeAdapter>().scales;
        Some(Bounds::new(
            bounds.origin + gpui::point(start, length(s.space.step_0)),
            gpui::size(
                (end - start).max(length(s.border.hairline)),
                length(s.typography.ui_md.line),
            ),
        ))
    }
}

#[cfg(test)]
mod tests;

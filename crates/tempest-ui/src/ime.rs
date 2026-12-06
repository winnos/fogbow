//! Native text services use global UTF-16 ranges over a provisional view snapshot.
use crate::foundation::Foundation;
use crate::state::input::{Composition, InputIdentity};
use crate::state::line_input::LineInput;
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
    fn native_line_target(&self) -> Option<&LineInput> {
        // The IME can query the filter before its first replacement moves focus.
        self.text_target().or_else(|| {
            self.structure_tree_focused()
                .then_some(&self.structure.filter)
        })
    }
    pub(crate) fn input_snapshot(&self) -> Option<(Buffer, SelectionSet)> {
        self.native_line_target()
            .map(LineInput::visible_snapshot)
            .or_else(|| self.visible_snapshot())
    }
    pub(crate) fn input_composition(&self) -> Option<&Composition> {
        if let Some(input) = self.native_line_target() {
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
        self.column_rollback_padding();
        self.clear_composition_mark();
    }

    fn clear_composition_mark(&mut self) {
        if let Some(input) = self.text_target_mut() {
            input.composition = None;
        }
        if let Some(identity) = self.input.composition.as_ref().map(|mark| mark.identity) {
            self.note_quality_composition(identity);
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
        if self
            .composition()
            .is_some_and(|composition| composition.text.is_empty())
            && self.column_cancel_composition()
        {
            return;
        }
        if self.composition().is_none() {
            self.column_rollback_padding();
        }
        let start = self.input_started();
        let now = self.input_now();
        let mut changed = false;
        if let Some(composition) = self.input.composition.take() {
            self.note_quality_composition(composition.identity);
            self.input.composition_generation += 1;
            if let Some(doc) = self
                .documents
                .active
                .filter(|id| !self.refactor_document_busy(*id))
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
                    .apply_composition_commit(&transaction, EditKind::Isolated, now)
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
        self.native_line_target().is_some()
            || (self.editor_focused()
                && !self.active_refactor_document_busy()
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
        let input = if self.structure_tree_focused() {
            Some(&mut self.structure.filter)
        } else {
            self.commit_composition();
            self.text_target_mut()
        };
        if let Some(input) = input {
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
        if self.native_line_target().is_none() {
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
        if self.structure_tree_focused() {
            return;
        }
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
        if self.structure_tree_focused() {
            self.focus_structure_filter(window, cx);
        }
        let now = self.input_now();
        if self.text_target().is_some_and(|input| !input.multiline) && text.contains(['\r', '\n']) {
            return;
        }
        let had_composition = self.input_composition().is_some();
        let explicit_range = range.is_some() && !had_composition;
        let Some(replacement) = self.replacement(range.clone(), text, None) else {
            return;
        };
        if had_composition && self.text_target().is_none() {
            self.clear_composition_mark();
        } else {
            self.clear_composition();
        }
        let kind = if had_composition {
            EditKind::Isolated
        } else {
            EditKind::Typing
        };
        if let Some(input) = self.text_target_mut() {
            changed = input.apply(&replacement.transaction(), kind, now);
        } else if !had_composition
            && let Some(changed_now) = self.column_insert(range, explicit_range, text, now)
        {
            changed = changed_now;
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
            let smart = smart.or_else(|| {
                (!had_composition && !explicit_range && matches!(text, ">" | "/"))
                    .then(|| doc.html_tag_typed(text, replacement.transaction()))
                    .flatten()
                    .map(|transaction| (transaction, Vec::new()))
            });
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
            let transaction = if text == ":"
                && self.settings.auto_indent
                && !had_composition
                && !explicit_range
                && crate::state::python_indent::supports(&doc.path)
            {
                crate::state::python_indent::colon(
                    doc.buffer.as_ref().expect("input buffer"),
                    &doc.selections,
                    &doc.indentation(&self.settings),
                )
                .unwrap_or(transaction)
            } else {
                transaction
            };
            let applied = if had_composition {
                doc.apply_composition_commit(&transaction, kind, now)
            } else {
                doc.apply_tag_edit(&transaction, kind, now)
            };
            if !had_composition && applied.is_ok() {
                doc.rewrap_column(&replacement.before);
            }
            changed = applied.is_ok_and(|records| records.iter().any(|r| !r.edits.is_empty()));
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
        if self.structure_tree_focused() {
            self.focus_structure_filter(window, cx);
        }
        if self.text_target().is_some_and(|input| !input.multiline) && text.contains(['\r', '\n']) {
            return;
        }
        let range = self.column_begin_composition(range);
        let Some(composition) = self.replacement(range, text, selected) else {
            return;
        };
        if let Some(input) = self.text_target_mut() {
            input.composition = Some(composition);
        } else {
            self.note_quality_composition(composition.identity);
            self.begin_composing_tag_edit(&composition.range);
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
        if let Some(input) = self.native_line_target() {
            let bounds = self.input.line_bounds?;
            let (buffer, _) = self.input_snapshot()?;
            if input.multiline {
                let line = crate::theme_adapter::length(
                    cx.global::<crate::theme_adapter::ThemeAdapter>()
                        .scales
                        .typography
                        .ui_md
                        .line,
                );
                let row = ((f32::from(point.y - bounds.origin.y) / f32::from(line)) as usize)
                    .min(buffer.line_count() - 1);
                let shaped = shape_field_row(&buffer, row, window, cx);
                let byte = shaped.closest_index_for_x(point.x - bounds.origin.x);
                return Some(buffer.byte_to_utf16_offset(buffer.line_to_byte(row) + byte));
            }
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
        use crate::theme_adapter::{ThemeAdapter, color};
        let input = self.native_line_target()?;
        let a = cx.global::<ThemeAdapter>();
        Some(shape_field_text(
            input.text().into(),
            color(a.theme.color.text_primary),
            window,
            cx,
        ))
    }
    fn target_range_bounds(
        &self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &Window,
        cx: &gpui::App,
    ) -> Option<Bounds<Pixels>> {
        let Some(input) = self.native_line_target() else {
            return self.input_range_bounds(range, bounds, window, cx);
        };
        use crate::theme_adapter::{ThemeAdapter, length};
        let (buffer, _) = self.input_snapshot()?;
        let start_byte = buffer.utf16_offset_to_byte(range.start);
        let end_byte = buffer.utf16_offset_to_byte(range.end);
        let row = if input.multiline {
            buffer.byte_to_line(start_byte)
        } else {
            0
        };
        let row_start = buffer.line_to_byte(row);
        let shaped = if input.multiline {
            shape_field_row(&buffer, row, window, cx)
        } else {
            self.shape_line_input(window, cx)?
        };
        let start = shaped.x_for_index(start_byte - row_start);
        let end = shaped.x_for_index((end_byte - row_start).min(shaped.text.len()));
        let s = &cx.global::<ThemeAdapter>().scales;
        let line = length(s.typography.ui_md.line);
        Some(Bounds::new(
            bounds.origin + gpui::point(start, line * row as f32),
            gpui::size((end - start).max(length(s.border.hairline)), line),
        ))
    }
}

pub(crate) fn shape_field_row(
    buffer: &Buffer,
    row: usize,
    window: &Window,
    cx: &gpui::App,
) -> gpui::ShapedLine {
    let a = cx.global::<crate::theme_adapter::ThemeAdapter>();
    let text = buffer.line(row).unwrap().to_string();
    shape_field_text(
        text.trim_end_matches('\n').into(),
        crate::theme_adapter::color(a.theme.color.text_primary),
        window,
        cx,
    )
}

pub(crate) fn shape_field_text(
    text: gpui::SharedString,
    ink: gpui::Hsla,
    window: &Window,
    cx: &gpui::App,
) -> gpui::ShapedLine {
    use crate::theme_adapter::{ThemeAdapter, length};
    let a = cx.global::<ThemeAdapter>();
    let run = gpui::TextRun {
        len: text.len(),
        font: gpui::font(a.ui_family()),
        color: ink,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(text, length(a.scales.typography.ui_md.size), &[run], None)
}

#[cfg(test)]
mod tests;

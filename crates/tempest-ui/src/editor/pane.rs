//! Layout inputs and vertical anchoring for a pane's document view.
use super::*;
use crate::state::editor_groups::GroupId;

impl Foundation {
    pub(crate) fn pane_editor(
        &self,
        group: GroupId,
        focused: bool,
        cx: &Context<Self>,
    ) -> Option<EditorElement> {
        if self.documents.groups.focused() == group {
            return self.editor(focused, cx);
        }
        let doc = self
            .documents
            .get(self.documents.groups.group(group)?.active?)?;
        let view = doc.view_of(group);
        Some(EditorElement {
            owner: cx.entity(),
            document: doc.id,
            buffer: doc.buffer.as_ref()?.snapshot(),
            selections: view.selections.clone(),
            occurrences: None,
            viewport: view.viewport.clone(),
            focused: false,
            caret_visible: false,
            version: (doc.version, 0),
            tab_width: doc.indentation(&self.settings).tab_width,
            marked: None,
            syntax: doc.syntax.spans.clone(),
            diagnostics: Diagnostics {
                entries: doc.diagnostics.entries.clone(),
                revision: doc.diagnostics.revision,
            },
            find: None,
            usages: UsagePaint {
                marks: if doc.usages.version == doc.version {
                    doc.usages.clone()
                } else {
                    Default::default()
                },
                preview: None,
            },
            inlays: self.inlay_snapshot(doc, None),
            guides: None,
            pane: group,
            primary: false,
            marked_more: Vec::new(),
            postfix_expression: None,
        })
    }

    pub(crate) fn display_map_of<'a>(
        &self,
        group: GroupId,
        doc: &'a Document,
        buffer: &Buffer,
        selections: &SelectionSet,
        preview: Option<&AppliedTransaction>,
    ) -> DisplayMapSnapshot<'a> {
        let view = doc.view_of(group);
        let source = match preview {
            Some(record) if !view.folds.is_identity() => {
                FoldSetSnapshot::Preview(view.fold_cache.previewed(
                    view.folds,
                    doc.version,
                    self.input.composition_generation,
                    record,
                ))
            }
            _ => FoldSetSnapshot::Committed(view.folds),
        };
        let reveal = view.fold_cache.effective(
            source.folds(),
            doc.version,
            self.input.composition_generation,
            buffer,
            selections,
            (group == self.documents.groups.focused() && self.find_reveal_pending())
                .then(|| self.find_current(doc, preview))
                .flatten(),
        );
        DisplayMapSnapshot { source, reveal }
    }
}

pub(super) fn restore_top(v: &mut Viewport, buffer: &Buffer, map: &DisplayMap, line: f32) {
    if std::mem::take(&mut v.restore_top)
        && let Some((byte, remainder)) = v.top_text
    {
        v.y = map.to_display(buffer.byte_to_line(byte.min(buffer.len_bytes()))) as f32 * line
            + remainder;
    }
}

pub(super) fn record_top(
    v: &mut Viewport,
    buffer: &Buffer,
    map: &DisplayMap,
    line: f32,
    display_rows: usize,
) {
    let display = ((v.y / line).ceil() as usize).min(display_rows.saturating_sub(1));
    v.top_text = Some((
        buffer.line_to_byte(map.to_buffer(display)),
        v.y - display as f32 * line,
    ));
}

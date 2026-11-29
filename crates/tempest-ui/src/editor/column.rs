//! Mouse selection and caret geometry for column blocks.

use super::*;
use crate::state::column::{self, ColumnBlock};
use tempest_text::Selection;

pub(crate) struct ColumnDrag {
    anchor: (usize, u32),
    byte: usize,
    version: u64,
    base: Option<(SelectionSet, Vec<u32>)>,
    started: bool,
}

fn cell_width(a: &ThemeAdapter, window: &Window) -> f32 {
    f32::from(shape("0".into(), color(a.theme.color.text_primary), a, window).width())
}

fn cell_at(x: f32, cell: f32) -> u32 {
    (x / cell).round() as u32
}

impl Foundation {
    pub(super) fn column_press(
        &mut self,
        byte: usize,
        x: f32,
        modifiers: Modifiers,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !modifiers.alt {
            return false;
        }
        self.input.column_drag = None;
        self.flush_pending_syntax(cx);
        self.commit_composition();
        let on_caret = self
            .documents
            .active()
            .is_some_and(|doc| doc.selections.selections.contains(&Selection::caret(byte)));
        let base = if !on_caret && modifiers.platform && modifiers.shift {
            self.documents.active().map(|doc| {
                let cells = doc
                    .views
                    .extras
                    .column
                    .block_for(&doc.selections)
                    .map(|block| block.virtual_cells.clone())
                    .unwrap_or_default();
                (doc.selections.clone(), cells)
            })
        } else {
            None
        };
        self.input.drag = None;
        self.alt_select_at(byte, cx);
        if !on_caret
            && let Some(doc) = self.documents.active()
            && let Some(buffer) = &doc.buffer
        {
            let cell = cell_width(cx.global::<ThemeAdapter>(), window);
            self.input.drag = Some(doc.id);
            self.input.drag_additive = true;
            self.input.column_drag = Some(ColumnDrag {
                anchor: (
                    buffer.byte_to_line(byte.min(buffer.len_bytes())),
                    cell_at(x, cell),
                ),
                byte,
                version: doc.version,
                base,
                started: false,
            });
        }
        true
    }

    pub(super) fn column_drag(
        &mut self,
        row: &DisplayRow,
        byte: usize,
        x: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.input.drag_additive {
            return false;
        }
        let Some(drag) = &self.input.column_drag else {
            return true;
        };
        let Some(doc) = self
            .documents
            .active()
            .filter(|doc| doc.version == drag.version)
        else {
            return true;
        };
        let Some(buffer) = &doc.buffer else {
            return true;
        };
        let a = cx.global::<ThemeAdapter>();
        let cell = cell_width(a, window);
        let head = (row.index, cell_at(x, cell));
        if !drag.started
            && byte == drag.byte
            && (head == drag.anchor || x <= row.x_for_byte(row.len))
        {
            return true;
        }
        let map = self.display_map_for(doc, buffer, &doc.selections, None);
        let tab_width = doc.indentation(&self.settings).tab_width;
        let mut viewport = doc.viewport.borrow_mut();
        let (mut block, mut capped) = column::build(
            buffer,
            drag.anchor,
            head,
            &|row| !map.is_hidden(row),
            &mut |row| {
                let line = buffer.line(row).unwrap().to_string();
                column::measure(line.trim_end_matches('\n'), cell, tab_width, |grapheme| {
                    *viewport
                        .glyph_widths
                        .entry(grapheme.to_owned())
                        .or_insert_with(|| {
                            f32::from(
                                shape(
                                    grapheme.to_owned(),
                                    color(a.theme.color.text_primary),
                                    a,
                                    window,
                                )
                                .width(),
                            )
                        })
                })
            },
            cell,
        );
        if let Some((base, cells)) = &drag.base {
            capped |= add_block(base, cells, &mut block);
        }
        drop(viewport);
        self.input.column_drag.as_mut().unwrap().started = true;
        self.set_column_block(block, capped, cx);
        true
    }
}

fn add_block(base: &SelectionSet, base_cells: &[u32], block: &mut ColumnBlock) -> bool {
    let mut cells = std::collections::BTreeMap::new();
    for (set, missing) in [
        (base, base_cells),
        (&block.set, block.virtual_cells.as_slice()),
    ] {
        for (selection, count) in set.selections.iter().zip(missing) {
            if selection.is_empty() {
                cells.insert(selection.head, *count);
            }
        }
    }
    let (set, capped) = column::add(base, block.clone());
    block.virtual_cells = set
        .selections
        .iter()
        .map(|selection| {
            if selection.is_empty() {
                cells.get(&selection.head).copied().unwrap_or(0)
            } else {
                0
            }
        })
        .collect();
    block.set = set;
    capped
}

pub(super) struct VirtualCarets<'a> {
    block: &'a ColumnBlock,
    cell: f32,
}

pub(super) fn block_for_element<'a>(
    editor: &EditorElement,
    cx: &'a App,
) -> Option<&'a ColumnBlock> {
    let doc = editor.owner.read(cx).documents.get(editor.document)?;
    if doc.version != editor.version.0 {
        return None;
    }
    doc.view_of(editor.pane)
        .extras
        .column
        .block_for(&editor.selections)
}

impl<'a> VirtualCarets<'a> {
    pub(super) fn new(
        block: Option<&'a ColumnBlock>,
        a: &ThemeAdapter,
        window: &Window,
    ) -> Option<Self> {
        let block = block.filter(|block| block.has_virtual_carets())?;
        Some(Self {
            block,
            cell: cell_width(a, window),
        })
    }

    pub(super) fn offset(&self, selection: Selection, primary: bool) -> f32 {
        let index = if primary {
            0
        } else {
            let secondary = &self.block.set.selections[1..];
            1 + secondary.partition_point(|s| s.range().start < selection.range().start)
        };
        self.block.virtual_cells[index] as f32 * self.cell
    }
}

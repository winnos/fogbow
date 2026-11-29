//! Input and caret geometry for column blocks.

use super::*;
use crate::state::column::{self, ColumnBlock, LineCells, corner};
use tempest_text::{Movement, Selection};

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

fn line_cells<'a>(
    buffer: &'a Buffer,
    tab_width: usize,
    cell: f32,
    viewport: &'a mut Viewport,
    a: &'a ThemeAdapter,
    window: &'a Window,
) -> impl FnMut(usize) -> LineCells + 'a {
    move |row| {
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
    }
}

impl Foundation {
    pub(super) fn column_press(
        &mut self,
        byte: usize,
        x: f32,
        event: &MouseDownEvent,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.input.column_drag = None;
        let modifiers = event.modifiers;
        if !modifiers.alt {
            return event.click_count == 1
                && (modifiers == Modifiers::default() || modifiers == Modifiers::shift())
                && self
                    .documents
                    .active()
                    .is_some_and(|doc| doc.views.extras.column.mode)
                && self.column_mode_press(byte, x, modifiers.shift, window, cx);
        }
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

    fn column_mode_press(
        &mut self,
        byte: usize,
        x: f32,
        extend: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.flush_pending_syntax(cx);
        self.commit_composition();
        let Some(doc) = self.documents.active() else {
            return false;
        };
        let Some(buffer) = &doc.buffer else {
            return false;
        };
        let a = cx.global::<ThemeAdapter>();
        let cell = cell_width(a, window);
        let byte = byte.min(buffer.len_bytes());
        let head = (buffer.byte_to_line(byte), cell_at(x, cell));
        let (anchor, block) = if extend {
            let map = self.display_map_for(doc, buffer, &doc.selections, None);
            let tab_width = doc.indentation(&self.settings).tab_width;
            let mut viewport = doc.viewport.borrow_mut();
            let mut cells = line_cells(buffer, tab_width, cell, &mut viewport, a, window);
            let anchor = match doc.views.extras.column.block_for(&doc.selections) {
                Some(block) => block.corners(buffer, &mut cells, cell).0,
                None => corner(
                    buffer,
                    doc.selections.selections[0].anchor,
                    &mut cells,
                    cell,
                ),
            };
            let block = column::build(
                buffer,
                anchor,
                head,
                &|row| !map.is_hidden(row),
                &mut cells,
                cell,
            );
            (anchor, Some(block))
        } else {
            (head, None)
        };
        let document = doc.id;
        self.input.drag = Some(document);
        self.input.column_drag = Some(ColumnDrag {
            anchor,
            byte,
            version: doc.version,
            base: None,
            started: extend,
        });
        if let Some((block, capped)) = block {
            self.set_column_block(block, capped, cx);
        } else {
            self.documents
                .get_mut(document)
                .unwrap()
                .views
                .extras
                .column
                .block = None;
            self.select_at(byte, false, false, cx);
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
        let Some(drag) = &self.input.column_drag else {
            return self.input.drag_additive;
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
            &mut line_cells(buffer, tab_width, cell, &mut viewport, a, window),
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

    pub(crate) fn column_move(
        &self,
        movement: Movement,
        extend: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<(ColumnBlock, bool)> {
        if !matches!(
            movement,
            Movement::Left | Movement::Right | Movement::Up | Movement::Down
        ) {
            return None;
        }
        let doc = self.documents.active()?;
        let column = &doc.views.extras.column;
        if !column.mode {
            return None;
        }
        let block = column.block_for(&doc.selections);
        if !extend && block.is_none() {
            return None;
        }
        let buffer = doc.buffer.as_ref()?;
        let map = self.display_map_for(doc, buffer, &doc.selections, None);
        let a = cx.global::<ThemeAdapter>();
        let cell = cell_width(a, window);
        let tab_width = doc.indentation(&self.settings).tab_width;
        let mut viewport = doc.viewport.borrow_mut();
        let mut cells = line_cells(buffer, tab_width, cell, &mut viewport, a, window);
        let initial;
        let block = if let Some(block) = block {
            block
        } else {
            let primary = doc.selections.selections[0];
            initial = ColumnBlock {
                anchor: corner(buffer, primary.anchor, &mut cells, cell),
                head: corner(buffer, primary.head, &mut cells, cell),
                set: SelectionSet {
                    selections: vec![primary],
                },
                virtual_cells: vec![0],
                remeasure_corners: false,
            };
            &initial
        };
        Some(column::step(
            buffer,
            block,
            movement,
            extend,
            &|row| !map.is_hidden(row),
            &mut cells,
            cell,
        ))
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

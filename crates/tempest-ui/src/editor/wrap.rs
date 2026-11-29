use super::*;
use crate::state::{
    editor_groups::GroupId,
    wrap::{self, Affinity, Navigation, RowSlice, Width, WrapKey, WrapMap},
};
use std::hash::{DefaultHasher, Hash, Hasher};

pub(super) fn navigation<'a>(
    owner: &'a Foundation,
    doc: &Document,
    pane: GroupId,
    selections: &SelectionSet,
) -> Option<&'a Navigation> {
    let (document, group, version, navigation) = owner.input.wrap_navigation.as_ref()?;
    (*document == doc.id && *group == pane && *version == doc.version)
        .then(|| navigation.for_selections(selections))
        .flatten()
}

fn text_width(v: &Viewport, a: &ThemeAdapter) -> f32 {
    (v.width - a.scales.space.step_4).max(0.)
}

fn key(doc: &Document, v: &Viewport, cell: f32, a: &ThemeAdapter) -> WrapKey {
    let mut metrics = DefaultHasher::new();
    a.scales.font.code.family.hash(&mut metrics);
    let style = &a.scales.typography.code_md;
    style.size.to_bits().hash(&mut metrics);
    style.weight.hash(&mut metrics);
    WrapKey {
        version: doc.version,
        width: text_width(v, a),
        cell,
        tab_width: v.tab_width,
        metrics_revision: metrics.finish(),
    }
}

pub(super) fn prepare(
    v: &mut Viewport,
    doc: &Document,
    pane: GroupId,
    buffer: &Buffer,
    folds: &DisplayMap,
    preview: Option<&AppliedTransaction>,
    cell: f32,
    a: &ThemeAdapter,
    window: &Window,
) -> Option<Rc<WrapMap>> {
    let view = doc.view_of(pane);
    if !wrap::enabled(
        false,
        false,
        view.extras.wrap.override_on,
        !doc.mode.language_features_enabled(),
    ) {
        if v.wrap.take().is_some() {
            v.content_width = 0.;
        }
        return None;
    }
    if v.wrap.is_none() {
        v.segments.clear();
    }
    let width = text_width(v, a);
    let line = a.scales.typography.code_md.line;
    let resized = v.wrap.as_ref().filter(|map| map.key().width != width);
    let anchor = if std::mem::take(&mut v.restore_top) {
        v.top_text
    } else {
        resized.and_then(|map| {
            if preview.is_none() && map.key().version == doc.version && map.matches(&map.key()) {
                Some(wrap::top_anchor(map, buffer, v.y, line))
            } else {
                v.top_text
            }
        })
    };
    let frame = refresh(v, doc, pane, buffer, folds, preview, cell, a, window, true)?;
    if let Some((byte, remainder)) = anchor {
        v.y = wrap::restore_top(
            &frame,
            buffer,
            (byte.min(buffer.len_bytes()), remainder),
            line,
        );
    }
    Some(frame)
}

pub(super) fn refresh(
    v: &mut Viewport,
    doc: &Document,
    pane: GroupId,
    buffer: &Buffer,
    folds: &DisplayMap,
    preview: Option<&AppliedTransaction>,
    cell: f32,
    a: &ThemeAdapter,
    window: &Window,
    rebuild: bool,
) -> Option<Rc<WrapMap>> {
    let key = key(doc, v, cell, a);
    let current = v.wrap.as_ref().is_some_and(|map| map.can_refresh(&key));
    if !current && !rebuild {
        return None;
    }
    if v.wrap
        .as_ref()
        .is_none_or(|map| map.key().metrics_revision != key.metrics_revision)
    {
        v.glyph_widths.clear();
    }
    let committed = doc.buffer.as_ref()?;
    let committed_folds = if preview.is_some() {
        doc.view_of(pane).folds.map()
    } else {
        folds
    };
    let mut glyph = |g: &str| {
        *v.glyph_widths.entry(g.to_owned()).or_insert_with(|| {
            shape(g.to_owned(), color(a.theme.color.text_primary), a, window)
                .width()
                .into()
        })
    };
    let mut width = Width {
        cell,
        tab_width: key.tab_width,
        glyph: &mut glyph,
        extra_before: None,
    };
    if current {
        Rc::make_mut(v.wrap.as_mut().unwrap()).refresh(committed, committed_folds, &mut width);
    } else {
        v.wrap = Some(Rc::new(WrapMap::build(
            committed,
            committed_folds,
            key.width,
            &mut width,
            key,
        )));
    }
    let committed = v.wrap.as_ref().unwrap();
    Some(match preview {
        Some(record) => Rc::new(committed.previewed(buffer, folds, record, &mut width)),
        None => committed.clone(),
    })
}

pub(super) fn settle(
    v: &mut Viewport,
    buffer: &Buffer,
    map: &WrapMap,
    head: usize,
    affinity: Affinity,
    find_reveal: Option<usize>,
    line: f32,
) -> Option<usize> {
    v.content_height = map.display_rows() as f32 * line;
    v.content_width = v.width;
    v.scroll_to(0., v.y);
    if v.last_head
        .replace(head)
        .is_some_and(|previous| previous != head)
    {
        v.reveal_caret = true;
    }
    let revealed_head = v.reveal_caret.then_some(head);
    if let Some(byte) = revealed_head {
        v.reveal(
            0.,
            map.locate(buffer, byte, affinity).display as f32 * line,
            line,
        );
    }
    if let Some(byte) = find_reveal {
        v.reveal(
            0.,
            map.locate(buffer, byte, Affinity::Downstream).display as f32 * line,
            line,
        );
    }
    revealed_head
}

pub(super) struct RowSource {
    pub display: usize,
    pub index: usize,
    pub slice: Option<RowSlice>,
    pub ordinal: usize,
}

pub(super) fn row_sources(
    map: Option<&WrapMap>,
    visible: Range<usize>,
    runs: &[Range<usize>],
    buffer: &Buffer,
) -> Vec<RowSource> {
    if let Some(map) = map {
        let mut lines = runs.iter().cloned().flatten().enumerate().peekable();
        return map
            .rows(buffer, visible)
            .into_iter()
            .map(|slice| {
                while lines.peek().unwrap().1 < slice.line {
                    lines.next();
                }
                RowSource {
                    display: slice.display,
                    index: slice.line,
                    ordinal: lines.peek().unwrap().0,
                    slice: Some(slice),
                }
            })
            .collect();
    }
    visible
        .zip(runs.iter().cloned().flatten())
        .enumerate()
        .map(|(ordinal, (display, index))| RowSource {
            display,
            index,
            slice: None,
            ordinal,
        })
        .collect()
}

pub(super) fn shape_row(
    buffer: &Buffer,
    slice: &RowSlice,
    tab_width: usize,
    spans: &[tempest_syntax::Span],
    diagnostics: &[crate::state::diagnostics::Diagnostic],
    a: &ThemeAdapter,
    window: &Window,
) -> TextSegment {
    let line_start = buffer.line_to_byte(slice.line);
    let source = buffer.slice(slice.bytes.clone()).unwrap().to_string();
    let (text, tabs) = expand_tabs_at(&source, slice.column, tab_width);
    TextSegment {
        source: slice.bytes.start - line_start..slice.bytes.end - line_start,
        x: slice.indent,
        text: shape_code(
            text,
            slice.bytes.clone(),
            &tabs,
            spans,
            diagnostics,
            a,
            window,
        ),
        tabs,
    }
}

pub(super) fn input_bounds(
    map: &WrapMap,
    buffer: &Buffer,
    range: Range<usize>,
    fold: Option<&Fold>,
    affinity: Affinity,
    v: &Viewport,
    gutter: f32,
    bounds: Bounds<Pixels>,
    a: &ThemeAdapter,
    window: &Window,
) -> Bounds<Pixels> {
    let start = fold.map_or(range.start, |fold| fold.start);
    let slice = map.locate(buffer, start, affinity);
    let part = shape_row(buffer, &slice, v.tab_width, &[], &[], a, window);
    let line_start = buffer.line_to_byte(slice.line);
    let left = part.x_for_byte(start - line_start);
    let (left, right) = if let Some(fold) = fold {
        let header = folded_header_layout(buffer, fold, left, a, window);
        let left = f32::from(header.placeholder.origin.x);
        (left, left)
    } else {
        (left, part.x_for_byte(range.end.saturating_sub(line_start)))
    };
    let s = &a.scales;
    let line = s.typography.code_md.line;
    Bounds::new(
        bounds.origin
            + point(
                length(gutter + left),
                length(s.space.step_1 + slice.display as f32 * line - v.y),
            ),
        size(length((right - left).max(s.border.hairline)), length(line)),
    )
}

pub(super) fn row_bytes(row: &DisplayRow, buffer: &Buffer) -> Range<usize> {
    let start = row.slice.as_ref().map_or(row.start, |slice| slice.start);
    let end = if row.ends_line {
        buffer.line_to_byte(row.index + 1)
    } else {
        row.start + row.len
    };
    start..end
}

pub(super) fn caret_row<'a>(
    rows: &'a [DisplayRow],
    buffer: &Buffer,
    head: usize,
    affinity: Affinity,
) -> Option<&'a DisplayRow> {
    let index = buffer.byte_to_line(head);
    rows.iter().find(|row| {
        row.index == index
            && row.slice.as_ref().is_none_or(|slice| {
                (head > slice.start
                    || (head == slice.start
                        && (!row.continuation || affinity == Affinity::Downstream)))
                    && (head < slice.end
                        || (head == slice.end && (row.ends_line || affinity == Affinity::Upstream)))
            })
    })
}

pub(super) fn marks(
    editor: &EditorElement,
    owner: &Foundation,
    map: &WrapMap,
    fold_generation: u64,
    height: f32,
    mark_height: f32,
) -> Vec<crate::state::problems::Mark> {
    owner
        .problems
        .borrow_mut()
        .wrap_marks(
            editor.document,
            &editor.diagnostics,
            &editor.buffer,
            map,
            (editor.version.0, editor.version.1, fold_generation),
            editor.pane,
            height,
            mark_height,
        )
        .to_vec()
}

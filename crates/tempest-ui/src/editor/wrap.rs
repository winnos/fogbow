use super::*;
use crate::state::{
    editor_groups::GroupId,
    wrap::{self, Affinity, Navigation, RowSlice, Width, WrapKey, WrapMap},
};
use std::hash::{DefaultHasher, Hash, Hasher};
use tempest_text::Movement;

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

/// What a caller reads from a partly measured map besides the visible rows.
#[derive(Clone, Copy)]
pub(super) struct Cover<'a> {
    /// Bytes the viewport may scroll to: a screen of rows around each is measured.
    pub reveal: &'a [usize],
    /// Caret bytes whose lines and neighbouring lines must be exact for row moves.
    pub carets: &'a [usize],
}

pub(super) fn prepare(
    v: &mut Viewport,
    doc: &Document,
    pane: GroupId,
    enabled: bool,
    buffer: &Buffer,
    folds: &DisplayMap,
    preview: Option<&AppliedTransaction>,
    cover: Cover<'_>,
    cell: f32,
    a: &ThemeAdapter,
    window: &Window,
) -> Option<Rc<WrapMap>> {
    if !enabled {
        if v.wrap.take().is_some() {
            v.content_width = 0.;
            v.restore_top |= v.top_text.is_some();
        }
        return None;
    }
    if v.wrap.is_none() {
        v.segments.clear();
    }
    let width = text_width(v, a);
    let line = a.scales.typography.code_md.line;
    let resized = v.wrap.as_ref().filter(|map| map.key().width != width);
    let restore_top = std::mem::take(&mut v.restore_top);
    let anchor = if restore_top || v.wrap.is_none() {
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
    let frame = sync(
        v,
        doc,
        pane,
        buffer,
        folds,
        preview,
        cell,
        a,
        window,
        Sync {
            rebuild: true,
            around: anchor.map(|(byte, _)| byte),
            cover,
            // Completion measures only the committed map; a composition's
            // preview is derived from it afterwards.
            complete: true,
        },
    )?;
    if let Some((byte, remainder)) = anchor {
        v.y = wrap::restore_top(
            &frame,
            buffer,
            (byte.min(buffer.len_bytes()), remainder),
            line,
        );
    }
    if !v.wrap.as_ref().is_some_and(|map| map.is_complete()) {
        window.request_animation_frame();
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
    cover: Cover<'_>,
    cell: f32,
    a: &ThemeAdapter,
    window: &Window,
) -> Option<Rc<WrapMap>> {
    sync(
        v,
        doc,
        pane,
        buffer,
        folds,
        preview,
        cell,
        a,
        window,
        Sync {
            rebuild: false,
            around: None,
            cover,
            complete: false,
        },
    )
}

struct Sync<'a> {
    rebuild: bool,
    /// The top text byte the caller restores itself after a rebuild or a
    /// sibling edit. Without it the top text at the scroll offset stays put.
    around: Option<usize>,
    cover: Cover<'a>,
    /// Measure one budgeted chunk of the remaining lines.
    complete: bool,
}

fn glyph_width(
    cache: &mut std::collections::HashMap<String, f32>,
    g: &str,
    a: &ThemeAdapter,
    window: &Window,
) -> f32 {
    *cache.entry(g.to_owned()).or_insert_with(|| {
        shape(g.to_owned(), color(a.theme.color.text_primary), a, window)
            .width()
            .into()
    })
}

fn sync(
    v: &mut Viewport,
    doc: &Document,
    pane: GroupId,
    buffer: &Buffer,
    folds: &DisplayMap,
    preview: Option<&AppliedTransaction>,
    cell: f32,
    a: &ThemeAdapter,
    window: &Window,
    plan: Sync<'_>,
) -> Option<Rc<WrapMap>> {
    let key = key(doc, v, cell, a);
    let current = v.wrap.as_ref().is_some_and(|map| map.can_refresh(&key));
    if !current && !plan.rebuild {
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
    let glyphs = &mut v.glyph_widths;
    let mut glyph = |g: &str| glyph_width(glyphs, g, a, window);
    let mut width = Width {
        cell,
        tab_width: key.tab_width,
        glyph: &mut glyph,
        extra_before: None,
    };
    if current {
        Rc::make_mut(v.wrap.as_mut().unwrap()).refresh(committed, committed_folds, &mut width);
    } else {
        v.wrap = Some(Rc::new(WrapMap::deferred(committed, committed_folds, key)));
    }
    if !v.wrap.as_ref().unwrap().is_complete() {
        let line = a.scales.typography.code_md.line;
        let screen = (v.height / line).ceil() as usize + 1;
        let map = Rc::make_mut(v.wrap.as_mut().unwrap());
        // The rows shown last frame stay where they are while lines around
        // and above them are measured.
        let anchor = wrap::top_anchor(map, committed, v.y, line);
        let shown = map
            .locate(committed, anchor.0, Affinity::Downstream)
            .display;
        let top = plan.around.unwrap_or(anchor.0);
        map.cover(committed, top, screen, 2 * screen, &mut width);
        for &byte in plan.cover.reveal {
            map.cover(committed, byte, screen, screen, &mut width);
        }
        map.measure_near(
            committed,
            plan.cover
                .carets
                .iter()
                .map(|&byte| committed.byte_to_line(byte.min(committed.len_bytes()))),
            &mut width,
        );
        if plan.complete && current {
            map.complete(committed, wrap::COMPLETION_BYTES, &mut width);
        }
        if plan.around.is_none()
            && map
                .locate(committed, anchor.0, Affinity::Downstream)
                .display
                != shown
        {
            v.y = wrap::restore_top(map, committed, anchor, line);
        }
    }
    let committed = v.wrap.as_ref().unwrap();
    Some(match preview {
        Some(record) => Rc::new(committed.previewed(buffer, folds, record, &mut width)),
        None => committed.clone(),
    })
}

/// The first row of a visible line, exact even before the line is measured.
pub(super) fn first_row(
    map: &WrapMap,
    buffer: &Buffer,
    line: usize,
    v: &mut Viewport,
    cell: f32,
    a: &ThemeAdapter,
    window: &Window,
) -> RowSlice {
    let glyphs = &mut v.glyph_widths;
    let mut glyph = |g: &str| glyph_width(glyphs, g, a, window);
    map.first_row(
        buffer,
        line,
        &mut Width {
            cell,
            tab_width: map.key().tab_width,
            glyph: &mut glyph,
            extra_before: None,
        },
    )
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

pub(super) struct RowSources {
    pub text: Vec<RowSource>,
    /// (Display row, declaration line) in display order.
    pub lens_rows: Vec<(usize, usize)>,
}

pub(super) fn row_sources(
    map: Option<&WrapMap>,
    visible: Range<usize>,
    runs: &[Range<usize>],
    buffer: &Buffer,
    folds: &DisplayMap,
) -> RowSources {
    let mut text = Vec::new();
    let mut lens_rows = Vec::new();
    if let Some(map) = map {
        text.reserve(visible.len());
        let mut lines = runs.iter().cloned().flatten().enumerate().peekable();
        for slice in map.rows(buffer, visible) {
            if slice.lens {
                lens_rows.push((slice.display, slice.line));
                continue;
            }
            while lines.peek().unwrap().1 < slice.line {
                lines.next();
            }
            text.push(RowSource {
                display: slice.display,
                index: slice.line,
                ordinal: lines.peek().unwrap().0,
                slice: Some(slice),
            });
        }
    } else if folds.has_lenses() {
        use crate::state::folds::DisplayRowKind;

        for (display, row) in folds.rows(visible) {
            match row {
                DisplayRowKind::Text(index) => text.push(RowSource {
                    display,
                    index,
                    slice: None,
                    ordinal: text.len(),
                }),
                DisplayRowKind::Lens(index) => lens_rows.push((display, index)),
            }
        }
    } else {
        text = visible
            .zip(runs.iter().cloned().flatten())
            .enumerate()
            .map(|(ordinal, (display, index))| RowSource {
                display,
                index,
                slice: None,
                ordinal,
            })
            .collect();
    }
    RowSources { text, lens_rows }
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
    let slice = map.locate(
        buffer,
        start,
        if fold.is_some() {
            Affinity::Upstream
        } else {
            affinity
        },
    );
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

pub(super) fn hit_at(
    map: &WrapMap,
    buffer: &Buffer,
    folds: &DisplayMapSnapshot<'_>,
    x: f32,
    y: f32,
    tab_width: usize,
    a: &ThemeAdapter,
    window: &Window,
) -> (usize, bool) {
    let line_height = a.scales.typography.code_md.line;
    let slice = map.row_at(buffer, (y / line_height).floor() as usize);
    let part = shape_row(buffer, &slice, tab_width, &[], &[], a, window);
    if slice.last
        && let Some(fold) = folds.header(slice.line)
    {
        let right = part.x_for_byte(part.source.end);
        let header = folded_header_layout(buffer, fold, right, a, window);
        if x >= right {
            return (
                fold.start,
                header.placeholder.contains(&point(
                    length(x),
                    length(y - slice.display as f32 * line_height),
                )),
            );
        }
    }
    (buffer.line_to_byte(slice.line) + part.hit_test(x), false)
}

impl Foundation {
    pub(crate) fn wrap_move(
        &mut self,
        movement: Movement,
        extend: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<Navigation> {
        if !matches!(
            movement,
            Movement::Up | Movement::Down | Movement::LineStart | Movement::LineEnd
        ) {
            self.input.wrap_navigation = None;
            return None;
        }
        let doc = self.documents.active()?;
        let buffer = doc.buffer.as_ref()?;
        let mut viewport = doc.viewport.borrow_mut();
        viewport.wrap.as_ref()?;
        let pane = doc.views.live;
        if !crate::soft_wrap::enabled(&self.settings, doc, pane) {
            return None;
        }
        let folds = self.display_map_for(doc, buffer, &doc.selections, None);
        let a = cx.global::<ThemeAdapter>();
        let cell =
            f32::from(shape("0".into(), color(a.theme.color.text_primary), a, window).width());
        viewport.sync_segments(
            (doc.version, self.input.composition_generation),
            doc.indentation(&self.settings).tab_width,
        );
        let carets: Vec<_> = doc
            .selections
            .selections
            .iter()
            .map(|selection| selection.head)
            .collect();
        let cover = Cover {
            reveal: &[],
            carets: &carets,
        };
        let map = refresh(
            &mut viewport,
            doc,
            pane,
            buffer,
            &folds,
            None,
            cover,
            cell,
            a,
            window,
        )?;
        let defaults;
        let current = if let Some(current) = navigation(self, doc, pane, &doc.selections) {
            current
        } else {
            defaults = Navigation::new(doc.selections.clone());
            &defaults
        };
        Some(match movement {
            Movement::Up | Movement::Down => wrap::move_vertical(
                &map,
                buffer,
                current,
                movement == Movement::Down,
                extend,
                &mut |row, byte| {
                    shape_row(buffer, row, viewport.tab_width, &[], &[], a, window)
                        .x_for_byte(byte - buffer.line_to_byte(row.line))
                },
                &mut |row, x| {
                    buffer.line_to_byte(row.line)
                        + shape_row(buffer, row, viewport.tab_width, &[], &[], a, window)
                            .hit_test(x)
                },
            ),
            _ => wrap::move_row_edge(&map, buffer, current, movement == Movement::LineEnd, extend),
        })
    }

    pub(super) fn record_wrap_hit(&mut self, row: &DisplayRow, byte: usize) {
        self.input.wrap_navigation = None;
        let Some(doc) = self.documents.active() else {
            return;
        };
        if row.slice.is_some()
            && !row.ends_line
            && byte == row.start + row.len
            && doc.selections.selections[0].head == byte
        {
            let nav = Navigation::after_upstream_hit(doc.selections.clone());
            self.input.wrap_navigation = Some((doc.id, doc.views.live, doc.version, nav));
        }
    }

    pub(super) fn fold_press_bounds(
        &self,
        row: &DisplayRow,
        row_top: Pixels,
        press: Point<Pixels>,
        bounds: Bounds<Pixels>,
        window: &Window,
        cx: &App,
    ) -> Bounds<Pixels> {
        let Some(doc) = self.documents.active() else {
            return bounds;
        };
        let mut viewport = doc.viewport.borrow_mut();
        if viewport.wrap.is_none() {
            return bounds;
        }
        let Some(buffer) = doc.buffer.as_ref() else {
            return bounds;
        };
        let folds = self.display_map_for(doc, buffer, &doc.selections, None);
        let a = cx.global::<ThemeAdapter>();
        let s = &a.scales;
        let cell =
            f32::from(shape("0".into(), color(a.theme.color.text_primary), a, window).width());
        viewport.sync_segments(
            (doc.version, self.input.composition_generation),
            doc.indentation(&self.settings).tab_width,
        );
        let Some(map) = self.settle_input_viewport(
            buffer,
            &doc.selections,
            None,
            &folds,
            &mut viewport,
            cell,
            a,
            window,
        ) else {
            return bounds;
        };
        if row.index >= buffer.line_count() {
            return bounds;
        }
        let display = map.fold_display_y(map.first_display(row.index));
        let line = s.typography.code_md.line;
        let projected_top =
            bounds.top() + length(s.space.step_1 + display as f32 * line - viewport.y);
        let fold_press_point = projected_top + (press.y - row_top);
        // Translate the input origin so the fold-only consumers still anchor
        // popovers at the actual gutter row on screen.
        let mut origin = bounds.origin;
        origin.y += press.y - fold_press_point;
        Bounds::new(origin, bounds.size)
    }
}

pub(super) fn fold_press(
    wrap: &WrapMap,
    buffer: &Buffer,
    folds: &DisplayMapSnapshot<'_>,
    press: Point<Pixels>,
    y: f32,
    bounds: Bounds<Pixels>,
    lanes: &GutterLanes,
    v: &Viewport,
    doc: &Document,
    a: &ThemeAdapter,
    window: &Window,
) -> Option<FoldPress> {
    let line = a.scales.typography.code_md.line;
    if y < 0. || y >= wrap.display_rows() as f32 * line {
        return None;
    }
    let slice = wrap.row_at(buffer, (y / line).floor() as usize);
    if slice.lens {
        return None;
    }
    let local_y = length(y - slice.display as f32 * line);
    let text_left = bounds.left() + length(lanes.width);
    let fold_right = bounds.left() + length(lanes.fold.end);
    let in_strip = slice.first && chevron_strip(fold_right, press.y - local_y, a).contains(&press);
    if let Some(fold) = folds.header(slice.line) {
        if in_strip {
            return Some(FoldPress::Unfold(slice.line));
        }
        if slice.last {
            let part = shape_row(buffer, &slice, v.tab_width, &[], &[], a, window);
            let header =
                folded_header_layout(buffer, fold, part.x_for_byte(part.source.end), a, window);
            if header
                .placeholder
                .contains(&point(press.x - text_left, local_y))
            {
                return Some(FoldPress::Unfold(slice.line));
            }
        }
    } else if in_strip && v.hovered && doc.mode.language_features_enabled() {
        let candidate = row_candidate(buffer, &doc.syntax.candidates, slice.line)?;
        return Fold::from_candidate(buffer, candidate).map(FoldPress::Collapse);
    }
    None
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

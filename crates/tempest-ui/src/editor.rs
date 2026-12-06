//! Viewport-only editor layout over shared rope snapshots and bounded shaped segments.
pub(crate) mod column;
mod guides;
mod pane;
mod sticky;
mod wrap;

mod breakpoints;
pub(crate) mod changes;
mod diagnostics;
mod run_lane;

mod inlays;

mod annotate;

pub(crate) mod inline_values;

mod coverage;

mod bookmarks;

use crate::state::editor::{
    LONG_LINE_BYTES, LineSegments, Segment, display_byte, expand_tabs, expand_tabs_at, source_byte,
};
use crate::{
    foundation::Foundation,
    state::{
        breakpoints::{BreakpointKind, BreakpointLook, breakpoint_look},
        diagnostics::{Diagnostics, Severity, hidden_severity},
        documents::{Document, DocumentId},
        editor::{GutterLanes, GutterMetrics, Viewport, visible_lines},
        folds::{DisplayMap, Fold, FoldReveal, Folds},
        snippet::VisibleSnippet,
    },
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{prelude::*, *};
use std::{cell::RefCell, ops::Range, rc::Rc, sync::Arc};
use tempest_text::{AppliedTransaction, Buffer, Selection, SelectionSet};
use unicode_segmentation::UnicodeSegmentation;

pub(crate) struct EditorElement {
    owner: Entity<Foundation>,
    document: DocumentId,
    buffer: Buffer,
    selections: SelectionSet,
    occurrences: Option<crate::state::occurrences::Session>,
    viewport: Rc<RefCell<Viewport>>,
    focused: bool,
    caret_visible: bool,
    version: (u64, u64),
    tab_width: usize,
    marked: Option<std::ops::Range<usize>>,
    syntax: Arc<Vec<tempest_syntax::Span>>,
    diagnostics: Diagnostics,
    find: Option<FindPaint>,
    usages: UsagePaint,
    inlays: crate::state::inlay_hints::Snapshot,
    guides: Option<guides::Snapshot>,
    pane: crate::state::editor_groups::GroupId,
    primary: bool,
    marked_more: Vec<Range<usize>>,
    postfix_expression: Option<Range<usize>>,
}
struct UsagePaint {
    marks: crate::state::usages::Usages,
    preview: Option<tempest_text::AppliedTransaction>,
}
impl UsagePaint {
    fn visible(
        &self,
        bytes: std::ops::Range<usize>,
    ) -> Arc<Vec<(std::ops::Range<usize>, tempest_lsp::highlight::Kind)>> {
        let mut source = bytes.clone();
        if let Some(record) = &self.preview {
            for edit in record.edits.iter().rev() {
                let inverse = |byte: usize, end: bool| {
                    if byte < edit.new_range.start {
                        byte
                    } else if byte <= edit.new_range.end {
                        if end {
                            edit.old_range.end
                        } else {
                            edit.old_range.start
                        }
                    } else {
                        byte - edit.new_range.len() + edit.old_range.len()
                    }
                };
                source = inverse(source.start, false)..inverse(source.end, true);
            }
        }
        let mut marks = crate::state::usages::Usages {
            ranges: Arc::new(self.marks.intersecting(source)),
            ..Default::default()
        };
        if let Some(record) = &self.preview {
            marks.edited(std::slice::from_ref(record), marks.version);
        }
        Arc::new(
            marks
                .ranges
                .iter()
                .filter(|(r, _)| {
                    #[cfg(test)]
                    crate::state::usages::MARK_VISITS.with(|n| n.set(n.get() + 1));
                    r.start < bytes.end && r.end > bytes.start
                })
                .cloned()
                .collect(),
        )
    }
}
#[cfg(test)]
thread_local! { pub(crate) static USAGE_ROW_LOOKUPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
fn usage_row_ranges<'a>(
    ranges: &'a [(std::ops::Range<usize>, tempest_lsp::highlight::Kind)],
    rows: &'a [DisplayRow],
    buffer: &'a Buffer,
) -> impl Iterator<
    Item = (
        &'a std::ops::Range<usize>,
        tempest_lsp::highlight::Kind,
        &'a DisplayRow,
    ),
> {
    let mut first = 0;
    ranges.iter().flat_map(move |(range, kind)| {
        // Starts are ordered; ends may be nested. Advance rows by each start,
        // then visit only the rows the range actually intersects.
        while first < rows.len() && wrap::row_bytes(&rows[first], buffer).end <= range.start {
            #[cfg(test)]
            USAGE_ROW_LOOKUPS.with(|n| n.set(n.get() + 1));
            first += 1;
        }
        rows[first..]
            .iter()
            .take_while(move |row| {
                #[cfg(test)]
                USAGE_ROW_LOOKUPS.with(|n| n.set(n.get() + 1));
                wrap::row_bytes(row, buffer).start < range.end
            })
            .map(move |row| (range, *kind, row))
    })
}
struct FindPaint {
    ranges: Arc<Vec<std::ops::Range<usize>>>,
    current: Option<std::ops::Range<usize>>,
    scope: Vec<std::ops::Range<usize>>,
    preview: Option<tempest_text::AppliedTransaction>,
}
impl FindPaint {
    fn visible(&self, bytes: std::ops::Range<usize>) -> crate::state::find::Marks {
        let mut source = bytes.clone();
        if let Some(record) = &self.preview {
            for edit in record.edits.iter().rev() {
                let inverse = |byte: usize, end: bool| {
                    if byte < edit.new_range.start {
                        byte
                    } else if byte <= edit.new_range.end {
                        if end {
                            edit.old_range.end
                        } else {
                            edit.old_range.start
                        }
                    } else {
                        byte - edit.new_range.len() + edit.old_range.len()
                    }
                };
                source = inverse(source.start, false)..inverse(source.end, true);
            }
        }
        let visible = |ranges: &[Range<usize>]| {
            let first = ranges.partition_point(|range| {
                range.end < source.start
                    || (self.preview.is_none() && !range.is_empty() && range.end == source.start)
            });
            let last = ranges.partition_point(|range| range.start < source.end);
            let visible = &ranges[first..last.max(first)];
            #[cfg(test)]
            FIND_RANGE_VISITS.with(|calls| calls.set(calls.get() + visible.len()));
            visible.to_vec()
        };
        let mut marks = crate::state::find::Marks {
            ranges: Arc::new(visible(&self.ranges)),
            scope: visible(&self.scope),
            ..Default::default()
        };
        if let Some(record) = &self.preview {
            marks.edited(std::slice::from_ref(record));
        }
        marks.current = self.current.clone();
        marks
    }
}
#[derive(Clone)]
struct TextSegment {
    source: std::ops::Range<usize>,
    x: f32,
    text: ShapedLine,
    tabs: Vec<(usize, usize)>,
}
impl TextSegment {
    fn x_for_byte(&self, byte: usize) -> f32 {
        self.x
            + f32::from(
                self.text.x_for_index(display_byte(
                    byte.saturating_sub(self.source.start)
                        .min(self.source.len()),
                    &self.tabs,
                )),
            )
    }
    fn hit_test(&self, x: f32) -> usize {
        let index = self.text.closest_index_for_x(length(x - self.x));
        let byte = source_byte(index, &self.tabs).min(self.source.len());
        // Toolkit glyph indices can fall inside an extended grapheme.
        let display = display_byte(byte, &self.tabs);
        let boundary = self
            .text
            .text
            .grapheme_indices(true)
            .map(|(i, _)| i)
            .chain(std::iter::once(self.text.len()))
            .min_by_key(|i| i.abs_diff(display))
            .unwrap_or(0);
        self.source.start + source_byte(boundary, &self.tabs)
    }
}
#[derive(Clone)]
struct Row {
    diagnostics: Vec<crate::state::diagnostics::Diagnostic>,
    index: usize,
    start: usize,
    len: usize,
    parts: Vec<TextSegment>,
    number: ShapedLine,
    inlays: Vec<inlays::Pill>,
}
impl Row {
    fn x_for_byte(&self, byte: usize) -> f32 {
        if !self.inlays.is_empty() {
            return inlays::x_for_byte(&self.parts, &self.inlays, byte);
        }
        let part = self
            .parts
            .iter()
            .find(|p| byte <= p.source.end)
            .unwrap_or_else(|| self.parts.last().unwrap());
        part.x_for_byte(byte)
    }
    fn hit_test(&self, x: f32) -> usize {
        let part = self
            .parts
            .iter()
            .find(|p| x <= p.x + f32::from(p.text.width()))
            .unwrap_or_else(|| self.parts.last().unwrap());
        if !self.inlays.is_empty() {
            return self.start + inlays::hit_test_part(part, x);
        }
        self.start + part.hit_test(x)
    }
}
#[derive(Clone)]
struct DisplayRow {
    display: usize,
    row: Row,
    header: Option<HeaderLayout>,
    hidden_severity: Option<Severity>,
    chevron: Option<Chevron>,
    change: Option<changes::RowChange>,
    breakpoint: Option<(BreakpointLook, BreakpointKind)>,
    breakpoint_tooltip: Option<String>,
    paused: bool,
    run_status: Option<tempest_test::Status>,
    continuation: bool,
    slice: Option<Range<usize>>,
    ends_line: bool,
    coverage: Option<tempest_test::LineState>,
    bookmark: Option<bookmarks::Mark>,
}
impl std::ops::Deref for DisplayRow {
    type Target = Row;

    fn deref(&self) -> &Self::Target {
        &self.row
    }
}

struct PaintRun {
    rows: Range<usize>,
    bytes: Range<usize>,
    snippet: VisibleSnippet,
}

pub(crate) struct Layout {
    rows: Vec<DisplayRow>,
    fold_viewport: Option<crate::state::measurement::FoldViewport>,
    runs: Vec<PaintRun>,
    marks: Vec<crate::state::problems::Mark>,
    caret_display: usize,
    hitbox: Hitbox,
    lanes: GutterLanes,
    line_height: f32,
    top: f32,
    coloured: bool,
    match_min_width: f32,
    navigation: Option<crate::state::wrap::Navigation>,
    sticky: Vec<sticky::Header>,
    annotate_hitbox: Option<Hitbox>,
    lens_rows: Vec<(usize, usize)>,
    code_vision: crate::code_vision::Frame,
}
// The normalized secondary tail is ordered and disjoint, so skip offscreen
// selections with two binary searches instead of walking the entire set.
fn visible_selections(
    set: &SelectionSet,
    bytes: std::ops::Range<usize>,
) -> Vec<(bool, tempest_text::Selection)> {
    let secondary = &set.selections[1..];
    let start = secondary.partition_point(|s| s.range().end < bytes.start);
    let end = secondary.partition_point(|s| s.range().start < bytes.end);
    let mut visible: Vec<_> = secondary[start..end].iter().map(|s| (false, *s)).collect();
    let primary = set.selections[0];
    if primary.range().end >= bytes.start && primary.range().start < bytes.end {
        visible.push((true, primary));
    }
    visible
}
fn line_number_ink(row: usize, primary_row: usize, a: &ThemeAdapter) -> Hsla {
    color(if row == primary_row {
        a.theme.color.editor_line_number_active
    } else {
        a.theme.color.editor_line_number
    })
}

fn find_row_ranges<'a>(
    ranges: &'a [std::ops::Range<usize>],
    rows: &'a [DisplayRow],
    buffer: &'a Buffer,
) -> impl Iterator<Item = (&'a std::ops::Range<usize>, &'a DisplayRow)> {
    let mut first = 0;
    rows.iter().flat_map(move |row| {
        let bytes = wrap::row_bytes(row, buffer);
        while first < ranges.len()
            && (ranges[first].end < bytes.start
                || (!ranges[first].is_empty() && ranges[first].end == bytes.start))
        {
            first += 1;
        }
        let last_row = row.ends_line && row.index + 1 == buffer.line_count();
        ranges[first..]
            .iter()
            .take_while(move |range| {
                range.start < bytes.end
                    || (last_row && range.is_empty() && range.start == bytes.end)
            })
            .map(move |range| (range, row))
    })
}

fn find_bounds(
    range: &std::ops::Range<usize>,
    row: &DisplayRow,
    buffer: &Buffer,
    viewport: &Viewport,
    layout: &Layout,
    bounds: Bounds<Pixels>,
    text_left: Pixels,
) -> Option<Bounds<Pixels>> {
    #[cfg(test)]
    FIND_BOUNDS_CALLS.with(|calls| calls.set(calls.get() + 1));
    let bytes = wrap::row_bytes(row, buffer);
    if (range.start >= bytes.end
        && !(range.is_empty()
            && range.start == bytes.end
            && row.ends_line
            && row.index + 1 == buffer.line_count()))
        || range.end < bytes.start
        || (!range.is_empty() && range.end == bytes.start)
    {
        return None;
    }
    let left = row.x_for_byte(range.start.saturating_sub(row.start).min(row.len));
    let right = if range.end >= bytes.end && row.ends_line && row.index + 1 < buffer.line_count() {
        viewport.width + viewport.x
    } else {
        row.x_for_byte(range.end.saturating_sub(row.start).min(row.len))
    };
    Some(Bounds::new(
        point(
            text_left + length(left - viewport.x),
            bounds.origin.y
                + length(layout.top + row.display as f32 * layout.line_height - viewport.y),
        ),
        size(
            length((right - left).max(layout.match_min_width)),
            length(layout.line_height),
        ),
    ))
}

#[cfg(test)]
thread_local! {
    static FIND_RANGE_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static FIND_BOUNDS_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

enum FoldSetSnapshot<'a> {
    Committed(&'a Folds),
    Preview(Rc<Folds>),
}

impl FoldSetSnapshot<'_> {
    fn folds(&self) -> &Folds {
        match self {
            Self::Committed(folds) => folds,
            Self::Preview(folds) => folds,
        }
    }
}

pub(crate) struct DisplayMapSnapshot<'a> {
    source: FoldSetSnapshot<'a>,
    reveal: Option<Rc<FoldReveal>>,
}

impl DisplayMapSnapshot<'_> {
    fn header(&self, row: usize) -> Option<&Fold> {
        let folds = self.source.folds();
        match &self.reveal {
            Some(reveal) => reveal.header(folds, row),
            None => folds.header(row),
        }
    }

    fn is_empty(&self) -> bool {
        if self.has_lenses() {
            return false;
        }
        let folds = self.source.folds();
        self.reveal
            .as_ref()
            .map_or_else(|| folds.is_empty(), |reveal| reveal.is_empty(folds))
    }

    fn generation(&self) -> u64 {
        self.reveal.as_ref().map_or_else(
            || self.source.folds().generation,
            |reveal| reveal.generation,
        )
    }
}

impl std::ops::Deref for DisplayMapSnapshot<'_> {
    type Target = DisplayMap;

    fn deref(&self) -> &Self::Target {
        self.reveal
            .as_ref()
            .map_or_else(|| self.source.folds().map(), |reveal| &reveal.map)
    }
}

impl Foundation {
    pub(crate) fn editor_snapshot(
        &self,
    ) -> Option<(Buffer, SelectionSet, Option<AppliedTransaction>)> {
        let doc = self.documents.active()?;
        let mut buffer = doc.buffer.as_ref()?.snapshot();
        let mut selections = doc.selections.clone();
        let preview = self.composition().map(|composition| {
            let block = doc.views.extras.column.block_for(&selections).is_some();
            composition
                .paint_transaction(&buffer, block)
                .apply(&mut buffer, &mut selections)
                .expect("validated composition preview")
        });
        Some((buffer, selections, preview))
    }

    pub(crate) fn visible_display_map(
        &self,
        preview: Option<&AppliedTransaction>,
    ) -> Option<DisplayMapSnapshot<'_>> {
        let doc = self.documents.active()?;
        if preview.is_some() {
            let (buffer, selections, _) = self.editor_snapshot()?;
            Some(self.display_map_for(doc, &buffer, &selections, preview))
        } else {
            Some(self.display_map_for(doc, doc.buffer.as_ref()?, &doc.selections, None))
        }
    }

    fn find_current(
        &self,
        doc: &crate::state::documents::Document,
        preview: Option<&AppliedTransaction>,
    ) -> Option<Range<usize>> {
        let mut current = crate::state::find::Marks {
            current: doc.find.current.clone(),
            ..Default::default()
        };
        if let Some(record) = preview {
            current.edited(std::slice::from_ref(record));
        }
        current.current
    }

    fn display_map_for<'a>(
        &self,
        doc: &'a crate::state::documents::Document,
        buffer: &Buffer,
        selections: &SelectionSet,
        preview: Option<&AppliedTransaction>,
    ) -> DisplayMapSnapshot<'a> {
        self.display_map_of(doc.views.live, doc, buffer, selections, preview)
    }

    fn find_reveal_pending(&self) -> bool {
        self.find
            .as_ref()
            .is_some_and(|find| find.reveal_current.get())
    }

    pub(crate) fn editor(&self, focused: bool, cx: &Context<Self>) -> Option<EditorElement> {
        let doc = self.documents.active()?;
        let (buffer, selections, preview) = self.editor_snapshot()?;
        let (marked, marked_more) = column::marked_ranges(self.composition(), preview.as_ref());
        let mut syntax = doc.syntax.spans.clone();
        let mut diagnostics = Diagnostics {
            entries: doc.diagnostics.entries.clone(),
            revision: doc.diagnostics.revision,
        };
        if let Some(record) = &preview {
            tempest_syntax::shift_spans(Arc::make_mut(&mut syntax), record);
            diagnostics.edited(std::slice::from_ref(record));
        }
        let inlays = self.inlay_snapshot(doc, preview.as_ref());
        Some(EditorElement {
            owner: cx.entity(),
            document: doc.id,
            buffer,
            selections,
            occurrences: self
                .occurrence_session()
                .filter(|session| session.highlight)
                .cloned(),
            viewport: doc.viewport.clone(),
            focused,
            caret_visible: self.caret_visible(cx),
            version: (doc.version, self.input.composition_generation),
            tab_width: doc.indentation(&self.settings).tab_width,
            marked,
            syntax,
            diagnostics,
            usages: UsagePaint {
                marks: if doc.usages.version == doc.version {
                    doc.usages.clone()
                } else {
                    Default::default()
                },
                preview: preview.clone(),
            },
            find: self.find_open().then(|| FindPaint {
                ranges: doc.find.ranges.clone(),
                current: self.find_current(doc, preview.as_ref()),
                scope: doc.find.scope.clone(),
                preview,
            }),
            inlays,
            guides: None,
            pane: self.documents.groups.focused(),
            primary: true,
            marked_more,
            postfix_expression: self.postfix_expression_highlight(doc),
        })
    }
    pub fn reveal_longest_line(&mut self, cx: &mut Context<Self>) {
        if let Some(doc) = self
            .documents
            .active
            .and_then(|id| self.documents.get_mut(id))
            && let Some(buffer) = &doc.buffer
        {
            let row = (0..buffer.line_count())
                .max_by_key(|row| buffer.line(*row).unwrap().len_bytes())
                .unwrap_or(0);
            doc.selections = SelectionSet::caret(buffer.line_to_byte(row));
            doc.viewport.borrow_mut().reveal_caret = true;
        }
        cx.notify();
    }
    pub fn scroll_editor_by_axis(&mut self, offset: f32, horizontal: bool, cx: &mut Context<Self>) {
        if let Some(doc) = self.documents.active() {
            let (x, y) = {
                let v = doc.viewport.borrow();
                (v.x, v.y)
            };
            self.scroll_editor(
                if horizontal { offset } else { x },
                if horizontal { y } else { offset },
                cx,
            );
        }
    }
    pub fn scroll_editor(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        self.diagnostic_hover.hide_on_scroll();
        if let Some(doc) = self.documents.active() {
            doc.viewport.borrow_mut().scroll_to(x, y);
            cx.notify();
        }
    }
}
#[cfg(test)]
thread_local! { static SHAPED_TEXT: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) }; }

#[cfg(test)]
pub(crate) fn take_shaped_text_bytes() -> usize {
    SHAPED_TEXT.with(|calls| calls.take().into_iter().sum())
}
fn shape(text: String, ink: Hsla, a: &ThemeAdapter, window: &Window) -> ShapedLine {
    let len = text.len();
    #[cfg(test)]
    SHAPED_TEXT.with(|calls| calls.borrow_mut().push(len));
    window.text_system().shape_line(
        text.into(),
        length(a.scales.typography.code_md.size),
        &[TextRun {
            len,
            font: {
                let mut font = a.font(true, &a.scales.typography.code_md, false);
                font.features = crate::theme_adapter::tabular_figures();
                font
            },
            color: ink,
            background_color: None,
            underline: None,
            strikethrough: None,
        }],
        None,
    )
}

fn code_runs(
    source: std::ops::Range<usize>,
    tabs: &[(usize, usize)],
    spans: &[tempest_syntax::Span],
    a: &ThemeAdapter,
) -> Vec<TextRun> {
    let mut runs = Vec::new();
    let mut cursor = source.start;
    let run = |len, token: Option<tempest_syntax::Token>| {
        let italic = token.is_some_and(|token| match token {
            tempest_syntax::Token::Comment => a.theme.syntax.comment.italic,
            tempest_syntax::Token::VariableBuiltin => a.theme.syntax.variable_builtin.italic,
            _ => false,
        });
        let mut font = a.font(true, &a.scales.typography.code_md, italic);
        font.features = crate::theme_adapter::tabular_figures();
        TextRun {
            len,
            font,
            color: color(token.map_or(a.theme.color.text_primary, |token| {
                a.theme.syntax.color_for(token.capture())
            })),
            background_color: None,
            underline: None,
            strikethrough: None,
        }
    };
    let display = |byte| display_byte(byte - source.start, tabs);
    for span in spans
        .iter()
        .skip_while(|span| span.range.end <= source.start)
        .take_while(|span| span.range.start < source.end)
    {
        let start = span.range.start.max(cursor);
        let end = span.range.end.min(source.end);
        if start >= end {
            continue;
        }
        if cursor < start {
            runs.push(run(display(start) - display(cursor), None));
        }
        runs.push(run(display(end) - display(start), Some(span.token)));
        cursor = end;
    }
    if cursor < source.end {
        runs.push(run(display(source.end) - display(cursor), None));
    }
    runs
}

fn diagnostic_code_runs(
    source: std::ops::Range<usize>,
    tabs: &[(usize, usize)],
    spans: &[tempest_syntax::Span],
    entries: &[crate::state::diagnostics::Diagnostic],
    a: &ThemeAdapter,
) -> Vec<TextRun> {
    let mut faded: Vec<std::ops::Range<usize>> = entries
        .iter()
        .filter(|d| d.unnecessary && d.range.start < source.end && d.range.end > source.start)
        .map(|d| d.range.start.max(source.start)..d.range.end.min(source.end))
        .collect();
    faded.sort_by_key(|range| range.start);
    let mut merged: Vec<std::ops::Range<usize>> = Vec::new();
    for range in faded {
        if let Some(previous) = merged
            .last_mut()
            .filter(|previous| previous.end >= range.start)
        {
            previous.end = previous.end.max(range.end);
        } else {
            merged.push(range);
        }
    }
    let faded: Vec<_> = merged
        .iter()
        .map(|range| {
            display_byte(range.start - source.start, tabs)
                ..display_byte(range.end - source.start, tabs)
        })
        .collect();
    let mut boundaries = vec![0, display_byte(source.end - source.start, tabs)];
    boundaries.extend(faded.iter().flat_map(|range| [range.start, range.end]));
    boundaries.sort_unstable();
    boundaries.dedup();
    let base = code_runs(source.clone(), tabs, spans, a);
    let mut result = Vec::new();
    let mut offset = 0;
    for run in base {
        let end = offset + run.len;
        let mut cursor = offset;
        for boundary in boundaries[boundaries.partition_point(|&byte| byte <= offset)
            ..boundaries.partition_point(|&byte| byte < end)]
            .iter()
            .copied()
            .chain(std::iter::once(end))
        {
            let mut part = run.clone();
            part.len = boundary - cursor;
            let index = faded.partition_point(|range| range.end <= cursor);
            let is_faded = faded.get(index).is_some_and(|range| range.start <= cursor);
            if is_faded {
                part.color = color(a.theme.color.text_muted);
            }
            result.push(part);
            cursor = boundary;
        }
        offset = end;
    }
    result
}

fn deprecated_code_runs(
    text: &str,
    source: std::ops::Range<usize>,
    tabs: &[(usize, usize)],
    entries: &[crate::state::diagnostics::Diagnostic],
    runs: Vec<TextRun>,
    a: &ThemeAdapter,
) -> Vec<TextRun> {
    let mut ranges = Vec::new();
    for d in entries.iter().filter(|d| d.deprecated) {
        let start = d.range.start.max(source.start);
        let end = d.range.end.min(source.end);
        if start >= end {
            continue;
        }
        let start = display_byte(start - source.start, tabs);
        let end = display_byte(end - source.start, tabs);
        let start = text
            .grapheme_indices(true)
            .map(|(i, _)| i)
            .take_while(|i| *i <= start)
            .last()
            .unwrap_or(0);
        let end = text
            .grapheme_indices(true)
            .map(|(i, _)| i)
            .find(|i| *i >= end)
            .unwrap_or(text.len());
        ranges.push(start..end);
    }
    let mut boundaries: Vec<_> = ranges.iter().flat_map(|r| [r.start, r.end]).collect();
    boundaries.sort_unstable();
    boundaries.dedup();
    let mut result = Vec::new();
    let mut offset = 0;
    for run in runs {
        let end = offset + run.len;
        let mut cursor = offset;
        for boundary in boundaries
            [boundaries.partition_point(|b| *b <= offset)..boundaries.partition_point(|b| *b < end)]
            .iter()
            .copied()
            .chain(std::iter::once(end))
        {
            let mut part = run.clone();
            part.len = boundary - cursor;
            if ranges.iter().any(|r| r.contains(&cursor)) {
                part.strikethrough = Some(StrikethroughStyle {
                    thickness: length(a.scales.metric.squiggle_thickness),
                    color: Some(part.color),
                });
            }
            result.push(part);
            cursor = boundary;
        }
        offset = end;
    }
    result
}

fn shape_code(
    text: String,
    source: std::ops::Range<usize>,
    tabs: &[(usize, usize)],
    spans: &[tempest_syntax::Span],
    diagnostics: &[crate::state::diagnostics::Diagnostic],
    a: &ThemeAdapter,
    window: &Window,
) -> ShapedLine {
    #[cfg(test)]
    SHAPED_TEXT.with(|calls| calls.borrow_mut().push(text.len()));
    let runs = diagnostic_code_runs(source.clone(), tabs, spans, diagnostics, a);
    let runs = deprecated_code_runs(&text, source, tabs, diagnostics, runs, a);
    window.text_system().shape_line(
        text.into(),
        length(a.scales.typography.code_md.size),
        &runs,
        None,
    )
}
/// Width probes are cached per distinct non-ASCII grapheme, not per segment.
/// ASCII uses Plex Mono's cell advance; no offscreen segment is shaped.
fn line_index(
    buffer: &Buffer,
    row: usize,
    cell: f32,
    v: &mut Viewport,
    a: &ThemeAdapter,
    window: &Window,
) -> Option<Arc<LineSegments>> {
    if buffer.line(row).unwrap().len_bytes() <= LONG_LINE_BYTES {
        return None;
    }
    Some(
        v.segments
            .entry(row)
            .or_insert_with(|| {
                let started = crate::measurement::enabled().then(std::time::Instant::now);
                let text = buffer.line(row).unwrap().to_string();
                let index = Arc::new(LineSegments::new(
                    text.trim_end_matches('\n'),
                    cell,
                    v.tab_width,
                    |g| {
                        *v.glyph_widths.entry(g.to_owned()).or_insert_with(|| {
                            f32::from(
                                shape(g.to_owned(), color(a.theme.color.text_primary), a, window)
                                    .width(),
                            )
                        })
                    },
                ));
                if let Some(started) = started {
                    crate::measurement::mark(&format!(
                        "long-line-index row={row} bytes={} segments={} build_ms={:.3}",
                        index.len,
                        index.parts.len(),
                        started.elapsed().as_secs_f64() * 1000.
                    ));
                }
                index
            })
            .clone(),
    )
}
fn position_x(
    buffer: &Buffer,
    byte: usize,
    cell: f32,
    v: &mut Viewport,
    a: &ThemeAdapter,
    window: &Window,
    map: &DisplayMap,
) -> f32 {
    let row = buffer.byte_to_line(byte);
    let start = buffer.line_to_byte(row);
    if let Some(index) = line_index(buffer, row, cell, v, a, window) {
        shape_part(
            buffer,
            start,
            &index.parts[index.at_byte(byte - start)],
            a,
            window,
        )
        .x_for_byte(byte - start)
    } else {
        if let Some(x) = inlays::position_x(v, buffer, row, start, byte, map, a, window) {
            return x;
        }
        let source = buffer.line(row).unwrap().to_string();
        let (text, tabs) = expand_tabs(source.trim_end_matches('\n'), v.tab_width);
        f32::from(
            shape(text, color(a.theme.color.text_primary), a, window)
                .x_for_index(display_byte(byte - start, &tabs)),
        )
    }
}

fn position_x_in(
    map: &DisplayMap,
) -> impl Fn(&Buffer, usize, f32, &mut Viewport, &ThemeAdapter, &Window) -> f32 + '_ {
    move |buffer, byte, cell, viewport, theme, window| {
        position_x(buffer, byte, cell, viewport, theme, window, map)
    }
}

pub(crate) fn fold_zoom(a: &ThemeAdapter) -> f32 {
    static BASE_CODE_SIZE: std::sync::LazyLock<f32> = std::sync::LazyLock::new(|| {
        crate::state::theme::Scales::load()
            .expect("embedded Squall scales")
            .typography
            .code_md
            .size
    });
    a.scales.typography.code_md.size / *BASE_CODE_SIZE
}

#[derive(Clone)]
struct HeaderLayout {
    text_right: f32,
    placeholder: Bounds<Pixels>,
    ellipsis: ShapedLine,
    closer: Option<ShapedLine>,
}

fn folded_header_layout(
    buffer: &Buffer,
    fold: &Fold,
    text_right: f32,
    a: &ThemeAdapter,
    window: &Window,
) -> HeaderLayout {
    let s = &a.scales;
    let zoom = fold_zoom(a);
    let ink = color(a.theme.color.editor_fold_placeholder_text);
    let ellipsis = shape("⋯".into(), ink, a, window);
    let closer = fold.closer.as_ref().and_then(|range| {
        let token = buffer.slice(range.clone()).ok()?.to_string();
        let text = if let Some((end, _)) = token.grapheme_indices(true).nth(16) {
            format!("{}…", &token[..end])
        } else {
            token
        };
        Some(shape(text, ink, a, window))
    });
    let pad = s.metric.fold_placeholder_pad_x * zoom;
    let width = pad * 2.
        + f32::from(ellipsis.width())
        + closer.as_ref().map_or(0., |text| {
            s.metric.fold_placeholder_closer_gap * zoom + f32::from(text.width())
        });
    let height = s
        .typography
        .code_md
        .line
        .min(s.typography.code_md.size + s.space.step_0_5 * zoom * 2.);
    let placeholder = Bounds::new(
        point(
            length(text_right + s.metric.fold_placeholder_gap * zoom),
            length((s.typography.code_md.line - height) / 2.),
        ),
        size(length(width), length(height)),
    );
    HeaderLayout {
        text_right,
        placeholder,
        ellipsis,
        closer,
    }
}

impl HeaderLayout {
    fn paint(
        &self,
        origin: Point<Pixels>,
        severity: Option<Severity>,
        a: &ThemeAdapter,
        window: &mut Window,
        cx: &mut App,
    ) {
        let s = &a.scales;
        let zoom = fold_zoom(a);
        let mut bounds = self.placeholder;
        bounds.origin += origin;
        // The native quad renderer takes literal radii, including for pills.
        let radius = length(s.radius.full).min(bounds.size.width.min(bounds.size.height) / 2.);
        let colors = &a.theme.color;
        let background = severity.map_or(colors.editor_fold_placeholder, |severity| {
            colors.fold_placeholder_tinted(severity.color(colors))
        });
        window.paint_quad(fill(bounds, color(background)).corner_radii(radius));
        let ellipsis = point(
            bounds.origin.x + length(s.metric.fold_placeholder_pad_x * zoom),
            origin.y,
        );
        let line = length(s.typography.code_md.line);
        self.ellipsis
            .paint(ellipsis, line, TextAlign::Left, None, window, cx)
            .expect("fold placeholder paint");
        if let Some(closer) = &self.closer {
            let x = ellipsis.x
                + self.ellipsis.width()
                + length(s.metric.fold_placeholder_closer_gap * zoom);
            #[cfg(test)]
            crate::fold_tests::observe_placeholder_text(
                bounds,
                ellipsis.x..ellipsis.x + self.ellipsis.width(),
                x..x + closer.width(),
            );
            closer
                .paint(
                    point(x, ellipsis.y),
                    line,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                )
                .expect("fold closer paint");
        }
    }
}

#[derive(Clone, Copy)]
enum Chevron {
    Folded,
    Expandable,
}

fn chevron_strip(text_left: Pixels, row_top: Pixels, a: &ThemeAdapter) -> Bounds<Pixels> {
    let pad = length(a.scales.metric.gutter_pad_right);
    Bounds::new(
        point(text_left - pad, row_top),
        size(pad, length(a.scales.typography.code_md.line)),
    )
}

impl Chevron {
    fn paint(
        self,
        strip: Bounds<Pixels>,
        row: usize,
        hovered: bool,
        a: &ThemeAdapter,
        window: &mut Window,
        cx: &App,
    ) {
        let glyph = length(
            (a.scales.metric.fold_chevron_size * fold_zoom(a))
                .min(a.scales.metric.gutter_pad_right)
                .min(a.scales.typography.code_md.line),
        );
        let offset = point(
            (strip.size.width - glyph) / 2.,
            (strip.size.height - glyph) / 2.,
        );
        let bounds = Bounds::new(strip.origin + offset, size(glyph, glyph));
        let (path, bytes): (_, &[u8]) = match self {
            Self::Folded => (
                "icons/chevron-right.svg",
                include_bytes!("../assets/icons/chevron-right.svg"),
            ),
            Self::Expandable => (
                "icons/chevron-down.svg",
                include_bytes!("../assets/icons/chevron-down.svg"),
            ),
        };
        let colors = &a.theme.color;
        let ink = color(if hovered {
            colors.editor_fold_chevron_hover
        } else {
            colors.editor_fold_chevron
        });
        if let Err(error) = window.paint_svg(
            bounds,
            path.into(),
            Some(bytes),
            Default::default(),
            ink,
            cx,
        ) {
            log::error!("could not paint the fold chevron: {error}");
            return;
        }
        #[cfg(test)]
        crate::fold_tests::observe_chevron(row, matches!(self, Self::Folded), strip, bounds);
        #[cfg(test)]
        crate::git_gutter_tests::observe_chevron(row, strip, bounds);
        #[cfg(not(test))]
        let _ = row;
    }
}

fn row_candidate<'a>(
    buffer: &Buffer,
    candidates: &'a [tempest_syntax::FoldCandidate],
    row: usize,
) -> Option<&'a tempest_syntax::FoldCandidate> {
    let start = buffer.line_to_byte(row);
    let candidate =
        candidates.get(candidates.partition_point(|candidate| candidate.start < start))?;
    (candidate.start < buffer.line_to_byte(row + 1)).then_some(candidate)
}

fn settle_viewport(
    v: &mut Viewport,
    buffer: &Buffer,
    map: &DisplayMap,
    head: usize,
    find_reveal: Option<usize>,
    cell: f32,
    a: &ThemeAdapter,
    window: &Window,
    wrapped: Option<(&crate::state::wrap::WrapMap, crate::state::wrap::Affinity)>,
) -> Option<usize> {
    let line = a.scales.typography.code_md.line;
    if let Some((map, affinity)) = wrapped {
        return wrap::settle(v, buffer, map, head, affinity, find_reveal, line);
    }
    v.content_height = map.display_rows(buffer.line_count()) as f32 * line;
    v.scroll_to(v.x, v.y);
    if v.last_head
        .replace(head)
        .is_some_and(|previous| previous != head)
    {
        v.reveal_caret = true;
    }
    let revealed_head = v.reveal_caret.then_some(head);
    let position_x = position_x_in(map);
    for byte in revealed_head.into_iter().chain(find_reveal) {
        let x = position_x(buffer, byte, cell, v, a, window);
        v.content_width = v.content_width.max(x + line);
        v.reveal(
            x,
            map.to_display(buffer.byte_to_line(byte)) as f32 * line,
            line,
        );
    }
    revealed_head
}

fn find_reveal_byte(primary: Selection, range: Range<usize>) -> usize {
    if primary.range() == range {
        primary.head
    } else {
        range.start
    }
}

pub(crate) fn gutter_metrics(a: &ThemeAdapter) -> GutterMetrics {
    let m = &a.scales.metric;
    GutterMetrics {
        pad_left: m.gutter_pad_left,
        marker_lane: m.gutter_marker_lane,
        pad_right: m.gutter_pad_right,
        min_digits: m.gutter_number_min_digits as usize,
    }
}

enum FoldPress {
    Unfold(usize),
    Collapse(Fold),
}

impl Foundation {
    pub(crate) fn gutter_lanes(
        &self,
        doc: Option<&Document>,
        line_count: usize,
        cell: f32,
        a: &ThemeAdapter,
    ) -> GutterLanes {
        let change = doc.map_or(0., |doc| self.change_lane_width(doc, a));
        let run = doc.map_or(0., |doc| self.run_lane_width(doc, a));
        let coverage = doc.map_or(0., |doc| self.coverage_lane_width(doc, a));
        let bookmark = doc
            .filter(|doc| doc.bookmark_edits.is_some() && !doc.is_diff() && doc.merge().is_none())
            .map_or(0., |_| a.scales.metric.gutter_bookmark_lane);
        GutterLanes::new(line_count, cell, gutter_metrics(a), run, change)
            .with_coverage_lane(coverage)
            .with_bookmark_lane(bookmark)
    }

    fn fold_press_at(
        &mut self,
        press: Point<Pixels>,
        bounds: Bounds<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let current = (|| {
            let doc = self.documents.active()?;
            let buffer = doc.buffer.as_ref()?;
            let map = self.visible_display_map(None)?;
            let a = cx.global::<ThemeAdapter>();
            let a = a.for_view_mode(self.view_mode.mode());
            let scales = &a.scales;
            let cell =
                f32::from(shape("0".into(), color(a.theme.color.text_primary), a, window).width());
            let lanes = self.gutter_lanes(Some(doc), buffer.line_count(), cell, a);
            let gutter = lanes.width;
            let mut v = doc.viewport.borrow_mut();
            v.sync_segments(
                (doc.version, self.input.composition_generation),
                doc.indentation(&self.settings).tab_width,
            );
            inlays::sync_snapshot(&mut v, self.inlay_snapshot(doc, None));
            let wrap = self.settle_input_viewport(
                buffer,
                &doc.selections,
                None,
                &map,
                &mut v,
                cell,
                a,
                window,
            );
            let line = scales.typography.code_md.line;
            let y = f32::from(press.y - bounds.origin.y) - scales.space.step_1 + v.y;
            if let Some(wrap) = wrap.as_deref() {
                return wrap::fold_press(
                    wrap, buffer, &map, press, y, bounds, &lanes, &v, doc, a, window,
                );
            }
            if y < 0. || y >= map.display_rows(buffer.line_count()) as f32 * line {
                return None;
            }
            let display = (y / line).floor() as usize;
            if map.has_lenses() {
                map.text_line(display)?;
            }
            let row = map.to_buffer(display);
            let top = bounds.origin.y + length(scales.space.step_1 + display as f32 * line - v.y);
            let text_left = bounds.origin.x + length(gutter);
            let in_strip =
                chevron_strip(bounds.left() + length(lanes.fold.end), top, a).contains(&press);
            if let Some(fold) = map.header(row) {
                if in_strip {
                    return Some(FoldPress::Unfold(row));
                }
                let position_x = position_x_in(&map);
                let text_right = position_x(buffer, fold.start, cell, &mut v, a, window);
                let header = folded_header_layout(buffer, fold, text_right, a, window);
                let local = point(press.x - text_left + length(v.x), press.y - top);
                return header
                    .placeholder
                    .contains(&local)
                    .then_some(FoldPress::Unfold(row));
            }
            if in_strip && v.hovered && doc.mode.language_features_enabled() {
                let candidate = row_candidate(buffer, &doc.syntax.candidates, row)?;
                return Fold::from_candidate(buffer, candidate).map(FoldPress::Collapse);
            }
            None
        })();
        self.input.drag = None;
        self.input.drag_additive = false;
        let Some(current) = current else { return };
        let Some(doc) = self
            .documents
            .active
            .and_then(|id| self.documents.get_mut(id))
        else {
            return;
        };
        let Some(buffer) = &doc.buffer else { return };
        doc.folds.intent += 1;
        let mut relocated = false;
        match current {
            FoldPress::Unfold(row) => {
                doc.folds.remove(row);
            }
            FoldPress::Collapse(fold) => {
                if doc.folds.insert(buffer, fold) {
                    relocated = doc.folds.relocate_heads(buffer, &mut doc.selections);
                }
            }
        }
        if relocated {
            doc.history.break_group();
            doc.syntax.expansion.clear();
            doc.viewport.borrow_mut().reveal_caret = true;
            doc.sync_fold_snippet();
            self.input.goal = None;
            self.reset_caret(cx);
        }
        cx.notify();
    }
}

impl Foundation {
    fn settle_input_viewport(
        &self,
        buffer: &Buffer,
        selections: &SelectionSet,
        preview: Option<&AppliedTransaction>,
        map: &DisplayMap,
        viewport: &mut Viewport,
        cell: f32,
        a: &ThemeAdapter,
        window: &Window,
    ) -> Option<Rc<crate::state::wrap::WrapMap>> {
        if viewport.height <= 0. {
            return None;
        }
        let primary = selections.selections[0];
        let find = self
            .find_reveal_pending()
            .then(|| self.find_current(self.documents.active()?, preview))
            .flatten()
            .map(|range| find_reveal_byte(primary, range))
            .filter(|&byte| Some(byte) != viewport.settled_input_find);
        let wrap = viewport
            .wrap
            .is_some()
            .then(|| {
                let doc = self.documents.active()?;
                let pane = doc.views.live;
                if !crate::soft_wrap::enabled(&self.settings, doc, pane) {
                    return None;
                }
                let reveal: Vec<_> = std::iter::once(primary.head).chain(find).collect();
                let cover = wrap::Cover {
                    reveal: &reveal,
                    carets: &[],
                };
                let map = wrap::refresh(
                    viewport, doc, pane, buffer, map, preview, cover, cell, a, window,
                )?;
                let affinity = wrap::navigation(self, doc, pane, selections)
                    .map_or_else(Default::default, |nav| nav.affinity(0));
                Some((map, affinity))
            })
            .flatten();
        let revealed_head = settle_viewport(
            viewport,
            buffer,
            map,
            primary.head,
            find,
            cell,
            a,
            window,
            wrap.as_ref()
                .map(|(map, affinity)| (map.as_ref(), *affinity)),
        );
        if revealed_head.is_some() {
            viewport.settled_input_head = revealed_head;
        }
        if find.is_some() {
            viewport.settled_input_find = find;
        }
        wrap.map(|(map, _)| map)
    }

    pub(crate) fn input_range_bounds(
        &self,
        range: std::ops::Range<usize>,
        bounds: Bounds<Pixels>,
        window: &Window,
        cx: &App,
    ) -> Option<Bounds<Pixels>> {
        let doc = self.documents.active()?;
        let (buffer, selections, preview) = self.editor_snapshot()?;
        let caret = range.is_empty();
        let range = self.column_ime_coordinates(preview.as_ref()).map_or_else(
            || buffer.utf16_offset_to_byte(range.start)..buffer.utf16_offset_to_byte(range.end),
            |coordinates| coordinates.paint_byte(range.start)..coordinates.paint_byte(range.end),
        );
        let map = self.display_map_for(doc, &buffer, &selections, preview.as_ref());
        let a = cx.global::<ThemeAdapter>();
        let a = a.for_view_mode(self.view_mode.mode());
        let s = &a.scales;
        let cell =
            f32::from(shape("0".into(), color(a.theme.color.text_primary), a, window).width());
        let gutter = self
            .gutter_lanes(Some(doc), buffer.line_count(), cell, a)
            .width;
        let start = range.start;
        let buffer_row = buffer.byte_to_line(start);
        let display = map.to_display(buffer_row);
        let row = map.outer_header(buffer_row).unwrap_or(buffer_row);
        let row_end = if row + 1 < buffer.line_count() {
            buffer.line_to_byte(row + 1) - 1
        } else {
            buffer.len_bytes()
        };
        let mut v = doc.viewport.borrow_mut();
        let key = (doc.version, self.input.composition_generation);
        v.sync_segments(key, doc.indentation(&self.settings).tab_width);
        inlays::sync_snapshot(&mut v, self.inlay_snapshot(doc, preview.as_ref()));
        let wrap = self.settle_input_viewport(
            &buffer,
            &selections,
            preview.as_ref(),
            &map,
            &mut v,
            cell,
            a,
            window,
        );
        if caret && row != buffer_row {
            return None;
        }
        if let Some(wrap) = wrap.as_deref() {
            let affinity = wrap::navigation(self, doc, doc.views.live, &selections)
                .filter(|_| caret && start == selections.selections[0].head)
                .map_or_else(Default::default, |nav| nav.affinity(0));
            return Some(wrap::input_bounds(
                wrap,
                &buffer,
                range,
                (row != buffer_row).then(|| map.header(row).unwrap()),
                affinity,
                &v,
                gutter,
                bounds,
                a,
                window,
            ));
        }
        let position_x = position_x_in(&map);
        let (left, right) = if row != buffer_row {
            let fold = map.header(row).expect("hidden row has a header");
            let text_right = position_x(&buffer, fold.start, cell, &mut v, a, window);
            let header = folded_header_layout(&buffer, fold, text_right, a, window);
            let placeholder_start = f32::from(header.placeholder.origin.x);
            (placeholder_start, placeholder_start)
        } else {
            let end = range.end.min(row_end).max(start);
            (
                position_x(&buffer, start, cell, &mut v, a, window),
                position_x(&buffer, end, cell, &mut v, a, window),
            )
        };
        Some(Bounds::new(
            bounds.origin
                + point(
                    length(gutter + left - v.x),
                    length(s.space.step_1 + display as f32 * s.typography.code_md.line - v.y),
                ),
            size(
                length((right - left).max(s.border.hairline)),
                length(s.typography.code_md.line),
            ),
        ))
    }
    pub(crate) fn input_index_at(
        &self,
        point: Point<Pixels>,
        window: &Window,
        cx: &App,
    ) -> Option<usize> {
        self.editor_hit_at(point, window, cx)
            .map(|(index, _)| index)
    }

    pub(crate) fn editor_hit_at(
        &self,
        point: Point<Pixels>,
        window: &Window,
        cx: &App,
    ) -> Option<(usize, bool)> {
        let doc = self.documents.active()?;
        let (document, bounds) = self.input.bounds?;
        if document != doc.id {
            return None;
        }
        let (buffer, selections, preview) = self.editor_snapshot()?;
        let coordinates = self.column_ime_coordinates(preview.as_ref());
        let ime_index = |byte| {
            coordinates.as_ref().map_or_else(
                || buffer.byte_to_utf16_offset(byte),
                |coordinates| coordinates.os_utf16(byte),
            )
        };
        let map = self.display_map_for(doc, &buffer, &selections, preview.as_ref());
        let a = cx.global::<ThemeAdapter>();
        let a = a.for_view_mode(self.view_mode.mode());
        let s = &a.scales;
        let cell =
            f32::from(shape("0".into(), color(a.theme.color.text_primary), a, window).width());
        let gutter = self
            .gutter_lanes(Some(doc), buffer.line_count(), cell, a)
            .width;
        let mut v = doc.viewport.borrow_mut();
        let key = (doc.version, self.input.composition_generation);
        v.sync_segments(key, doc.indentation(&self.settings).tab_width);
        inlays::sync_snapshot(&mut v, self.inlay_snapshot(doc, preview.as_ref()));
        let wrap = self.settle_input_viewport(
            &buffer,
            &selections,
            preview.as_ref(),
            &map,
            &mut v,
            cell,
            a,
            window,
        );
        let x = f32::from(point.x - bounds.origin.x) - gutter + v.x;
        let y = f32::from(point.y - bounds.origin.y) - s.space.step_1 + v.y;
        if let Some(wrap) = wrap.as_deref() {
            if map.has_lenses()
                && wrap
                    .row_at(&buffer, (y / s.typography.code_md.line).floor() as usize)
                    .lens
            {
                return None;
            }
            let (byte, placeholder) =
                wrap::hit_at(wrap, &buffer, &map, x, y, v.tab_width, a, window);
            return Some((ime_index(byte), placeholder));
        }
        let row = (y.max(0.) / s.typography.code_md.line).floor() as usize;
        let display = row.min(map.display_rows(buffer.line_count()) - 1);
        if map.has_lenses() {
            map.text_line(display)?;
        }
        let row = map.to_buffer(display);
        if let Some(fold) = map.header(row) {
            let position_x = position_x_in(&map);
            let text_right = position_x(&buffer, fold.start, cell, &mut v, a, window);
            let header = folded_header_layout(&buffer, fold, text_right, a, window);
            if x >= header.text_right {
                let y = f32::from(point.y - bounds.origin.y) - s.space.step_1 + v.y
                    - display as f32 * s.typography.code_md.line;
                let on_placeholder = header
                    .placeholder
                    .contains(&gpui::point(length(x), length(y)));
                return Some((ime_index(fold.start), on_placeholder));
            }
        }
        let start = buffer.line_to_byte(row);
        let byte = if let Some(index) = line_index(&buffer, row, cell, &mut v, a, window) {
            let parts = &index.parts[index.visible(x, 0.)];
            let part = parts
                .iter()
                .find(|p| p.x + p.width >= x)
                .unwrap_or_else(|| parts.last().unwrap());
            start + shape_part(&buffer, start, part, a, window).hit_test(x)
        } else if let Some(byte) = inlays::hit_test(&v, &buffer, row, start, x, &map, a, window) {
            start + byte
        } else {
            let source = buffer.line(row).unwrap().to_string();
            let source = source.trim_end_matches('\n');
            let (text, tabs) = expand_tabs(source, v.tab_width);
            start
                + TextSegment {
                    source: 0..source.len(),
                    x: 0.,
                    text: shape(text, color(a.theme.color.text_primary), a, window),
                    tabs,
                }
                .hit_test(x)
        };
        Some((ime_index(byte), false))
    }
}
fn shape_part(
    buffer: &Buffer,
    row_start: usize,
    part: &Segment,
    a: &ThemeAdapter,
    window: &Window,
) -> TextSegment {
    shape_coloured_part(buffer, row_start, part, &[], &[], a, window)
}
fn shape_coloured_part(
    buffer: &Buffer,
    row_start: usize,
    part: &Segment,
    spans: &[tempest_syntax::Span],
    diagnostics: &[crate::state::diagnostics::Diagnostic],
    a: &ThemeAdapter,
    window: &Window,
) -> TextSegment {
    let source = buffer
        .slice(row_start + part.bytes.start..row_start + part.bytes.end)
        .unwrap()
        .to_string();
    let (text, tabs) = expand_tabs_at(&source, part.column, part.tab_width);
    TextSegment {
        source: part.bytes.clone(),
        x: part.x,
        text: shape_code(
            text,
            row_start + part.bytes.start..row_start + part.bytes.end,
            &tabs,
            spans,
            diagnostics,
            a,
            window,
        ),
        tabs,
    }
}
impl IntoElement for EditorElement {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}
impl Element for EditorElement {
    type RequestLayoutState = ();
    type PrepaintState = Layout;
    fn id(&self) -> Option<ElementId> {
        Some("editor-text".into())
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let style = Style {
            size: size(relative(1.).into(), relative(1.).into()),
            ..Default::default()
        };
        (window.request_layout(style, [], cx), ())
    }
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Layout {
        let a = cx.global::<ThemeAdapter>();
        let a = a.for_view_mode(self.owner.read(cx).view_mode.mode());
        let s = &a.scales;
        let line_height = s.typography.code_md.line;
        let match_min_width = s.border.indicator;
        let cell: f32 = shape("0".into(), color(a.theme.color.text_primary), a, window)
            .width()
            .into();
        let owner = self.owner.read(cx);
        let doc = owner.documents.get(self.document);
        let annotate_width = length(doc.map_or(0., |doc| owner.annotate_lane_width(doc, cell, a)));
        let (annotate_bounds, bounds) = annotate::split(bounds, annotate_width);
        let annotate_hitbox = (annotate_bounds.size.width > Pixels::ZERO)
            .then(|| window.insert_hitbox(annotate_bounds, HitboxBehavior::Normal));
        let lanes = owner.gutter_lanes(doc, self.buffer.line_count(), cell, a);
        let coverage = doc.and_then(|doc| owner.coverage_marks(doc));
        let gutter = lanes.width;
        let test_file = doc
            .filter(|_| !lanes.run.is_empty())
            .and_then(Document::key)
            .map(|key| key.path());
        let cargo_main = doc
            .filter(|_| !lanes.run.is_empty())
            .and_then(|doc| owner.cargo_main_row(doc));
        let map = doc.map(|doc| {
            owner.display_map_of(
                self.pane,
                doc,
                &self.buffer,
                &self.selections,
                self.usages.preview.as_ref(),
            )
        });
        let identity = DisplayMap::default();
        let display_map = map.as_deref().unwrap_or(&identity);
        let marker_preview = doc
            .zip(self.usages.preview.as_ref())
            .and_then(|(doc, record)| doc.changes.preview(record));
        let change_markers = marker_preview
            .as_ref()
            .or_else(|| doc.map(|doc| &doc.changes));
        let breakpoints = doc
            .filter(|doc| doc.supports_breakpoints())
            .map(|doc| &doc.breakpoints);
        let breakpoint_preview = breakpoints
            .zip(self.usages.preview.as_ref())
            .filter(|(lines, _)| !lines.rows().is_empty())
            .map(|(lines, record)| {
                let mut lines = lines.clone();
                lines.edited(std::slice::from_ref(record));
                lines
            });
        let breakpoints = breakpoint_preview.as_ref().or(breakpoints);
        let controller = &owner.debug.controller;
        let live_source = doc.and_then(|doc| doc.key()).filter(|_| controller.live());
        let enabled_lines = live_source
            .and(breakpoints)
            .map(|lines| lines.enabled_lines());
        let paused_row = doc.and_then(|doc| owner.paused_row(doc));
        let mut v = self.viewport.borrow_mut();
        v.sync_segments(self.version, self.tab_width);
        if !v.inlays.is_empty() && self.inlays.is_empty() {
            v.content_width = 0.;
        }
        v.inlays = self.inlays.clone();
        let previous_size = (v.width, v.height);
        v.width = (f32::from(bounds.size.width) - gutter).max(0.);
        v.height = (f32::from(bounds.size.height) - s.space.step_1).max(0.);
        let resized = previous_size != (v.width, v.height);
        let reveal: Vec<_> = std::iter::once(self.selections.selections[0].head)
            .chain(
                self.find
                    .as_ref()
                    .and_then(|find| find.current.clone())
                    .map(|range| range.start),
            )
            .collect();
        let wrap = doc.and_then(|doc| {
            wrap::prepare(
                &mut v,
                doc,
                self.pane,
                crate::soft_wrap::enabled(&owner.settings, doc, self.pane),
                &self.buffer,
                display_map,
                self.usages.preview.as_ref(),
                wrap::Cover {
                    reveal: &reveal,
                    carets: &[],
                },
                cell,
                a,
                window,
            )
        });
        let display_rows = wrap.as_ref().map_or_else(
            || display_map.display_rows(self.buffer.line_count()),
            |map| map.display_rows(),
        );
        if wrap.is_none() {
            pane::restore_top(&mut v, &self.buffer, display_map, line_height);
        }
        let primary = self.selections.selections[0];
        let head = primary.head;
        let navigation = wrap.as_ref().and_then(|_| {
            doc.and_then(|doc| wrap::navigation(owner, doc, self.pane, &self.selections))
                .cloned()
        });
        let affinity = navigation
            .as_ref()
            .map_or_else(Default::default, |nav| nav.affinity(0));
        let input_head = v.settled_input_head.take();
        let input_find = v.settled_input_find.take();
        // An anchor query may have settled against the previous viewport's size.
        v.reveal_caret |= resized && input_head == Some(head);
        let caret_row = self.buffer.byte_to_line(head);
        let caret_display = wrap.as_ref().map_or_else(
            || display_map.to_display(caret_row),
            |map| map.locate(&self.buffer, head, affinity).display,
        );
        let find_reveal = self
            .find
            .as_ref()
            .filter(|_| owner.find_reveal_pending())
            .and_then(|find| find.current.clone())
            .map(|range| find_reveal_byte(primary, range))
            .filter(|&byte| resized || Some(byte) != input_find);
        let sticky_doc = doc.filter(|doc| {
            owner.editor_aids_enabled
                && owner.settings.sticky_lines
                && doc.mode.language_features_enabled()
        });
        if sticky_doc.is_none() {
            v.sticky = Default::default();
            v.top_inset = 0.;
        }
        let revealed_head = settle_viewport(
            &mut v,
            &self.buffer,
            display_map,
            head,
            find_reveal,
            cell,
            a,
            window,
            wrap.as_deref().map(|map| (map, affinity)),
        );
        let sticky = sticky_doc.map_or_else(Vec::new, |doc| {
            let view = sticky::View {
                editor: self,
                doc,
                folds: display_map,
                wrap: wrap.as_deref(),
                max: owner.settings.sticky_lines_max as usize,
            };
            let reveal = find_reveal
                .map(|byte| (byte, Default::default()))
                .or_else(|| revealed_head.map(|byte| (byte, affinity)));
            view.layout(&mut v, cell, reveal, a, window)
        });
        v.top_inset = sticky.len() as f32 * line_height;
        v.visible = visible_lines(v.y, v.height, line_height, display_rows);
        let buffer_runs = wrap.as_ref().map_or_else(
            || display_map.runs(v.visible.clone()).collect(),
            |map| map.line_runs(v.visible.clone()),
        );
        let header_windows: Vec<_> = buffer_runs
            .iter()
            .map(|run| self.buffer.line_to_byte(run.start)..self.buffer.line_to_byte(run.end))
            .collect();
        let mut candidates = owner
            .documents
            .get(self.document)
            .map(|doc| doc.syntax.candidates.clone())
            .unwrap_or_default();
        if let Some(record) = &self.usages.preview {
            crate::state::syntax::shift_candidates(Arc::make_mut(&mut candidates), record);
        }
        let mut diagnostics_by_line = crate::state::diagnostics::visible_diagnostics_in_runs(
            &self.diagnostics.entries,
            &self.buffer,
            &buffer_runs,
        );
        let row_sources = wrap::row_sources(
            wrap.as_deref(),
            v.visible.clone(),
            &buffer_runs,
            &self.buffer,
            display_map,
        );
        let wrap::RowSources {
            text: row_sources,
            lens_rows,
        } = row_sources;
        let bookmark_rows = bookmarks::rows(owner, doc, &lanes);
        let rows = row_sources
            .into_iter()
            .map(|source| {
                let (display, index) = (source.display, source.index);
                let start = self.buffer.line_to_byte(index);
                let mut row_inlays = Vec::new();
                let row_diagnostics = &diagnostics_by_line[source.ordinal];
                let continuation = source.slice.as_ref().is_some_and(|slice| !slice.first);
                let ends_line = source.slice.as_ref().is_none_or(|slice| slice.last);
                let (len, parts, width) = if let Some(slice) = &source.slice {
                    let part = wrap::shape_row(
                        &self.buffer,
                        slice,
                        v.tab_width,
                        &self.syntax,
                        row_diagnostics,
                        a,
                        window,
                    );
                    let width = part.x + f32::from(part.text.width());
                    (part.source.end, vec![part], width)
                } else if let Some(segments) =
                    line_index(&self.buffer, index, cell, &mut v, a, window)
                {
                    let parts = segments.parts[segments.visible(v.x, v.width)]
                        .iter()
                        .map(|part| {
                            shape_coloured_part(
                                &self.buffer,
                                start,
                                part,
                                &self.syntax,
                                row_diagnostics,
                                a,
                                window,
                            )
                        })
                        .collect();
                    (segments.len, parts, segments.width)
                } else if let Some(built) = inlays::row(
                    &v,
                    &self.buffer,
                    index,
                    start,
                    map.as_ref()
                        .and_then(|map| map.header(index))
                        .map(|fold| fold.start - start),
                    &self.syntax,
                    row_diagnostics,
                    a,
                    window,
                ) {
                    row_inlays = built.pills;
                    (built.len, built.parts, built.width)
                } else {
                    let source = self.buffer.line(index).unwrap().to_string();
                    let source = source.trim_end_matches('\n');
                    let (text, tabs) = expand_tabs(source, v.tab_width);
                    let text = shape_code(
                        text,
                        start..start + source.len(),
                        &tabs,
                        &self.syntax,
                        row_diagnostics,
                        a,
                        window,
                    );
                    let width = f32::from(text.width());
                    (
                        source.len(),
                        vec![TextSegment {
                            source: 0..source.len(),
                            x: 0.,
                            text,
                            tabs,
                        }],
                        width,
                    )
                };
                let after_header = || {
                    let fold_display = wrap
                        .as_ref()
                        .map_or(display, |map| map.fold_display_y(display));
                    display_map.to_buffer(fold_display + 1)
                };
                let (fold, hidden_severity) = map.as_ref().map_or((None, None), |map| {
                    let fold = map.header(index);
                    let severity = fold.and_then(|_| {
                        let first = self.buffer.line_to_byte(index + 1);
                        let after = after_header();
                        let end = if after == self.buffer.line_count() {
                            self.buffer.len_bytes() + 1
                        } else {
                            self.buffer.line_to_byte(after)
                        };
                        hidden_severity(&self.diagnostics.entries, row_diagnostics, first..end)
                    });
                    (fold, severity)
                });
                let header = fold.filter(|_| ends_line).map(|fold| {
                    let position_x = position_x_in(display_map);
                    let text_right = parts
                        .last()
                        .filter(|part| part.source.end == len)
                        .map_or_else(
                            || position_x(&self.buffer, fold.start, cell, &mut v, a, window),
                            |part| part.x_for_byte(len),
                        );
                    folded_header_layout(&self.buffer, fold, text_right, a, window)
                });
                if wrap.is_none() {
                    let right = header
                        .as_ref()
                        .map_or(width, |header| f32::from(header.placeholder.right()));
                    v.content_width = v.content_width.max(right + s.space.step_4);
                }
                let chevron = if continuation {
                    None
                } else if fold.is_some() {
                    Some(Chevron::Folded)
                } else if v.hovered && row_candidate(&self.buffer, &candidates, index).is_some() {
                    Some(Chevron::Expandable)
                } else {
                    None
                };
                let requested_line = (!continuation)
                    .then(|| u32::try_from(index).ok()?.checked_add(1))
                    .flatten();
                let verification = live_source
                    .zip(enabled_lines.as_ref())
                    .zip(requested_line)
                    .and_then(|((key, lines), line)| {
                        let enabled_index = lines.binary_search(&line).ok()?;
                        let reply = controller.breakpoint(key.path(), enabled_index);
                        Some((
                            reply.is_some_and(|bp| bp.verified),
                            reply
                                .and_then(|bp| bp.line)
                                .filter(|resolved| *resolved != line),
                            reply.and_then(|bp| bp.message.as_deref()),
                        ))
                    });
                DisplayRow {
                    display,
                    bookmark: bookmark_rows
                        .get(&index)
                        .copied()
                        .filter(|_| !continuation)
                        .map(bookmarks::Mark::from),
                    header,
                    hidden_severity,
                    chevron,
                    run_status: if !continuation && cargo_main == Some(index) {
                        Some(tempest_test::Status::Unknown)
                    } else {
                        test_file.filter(|_| !continuation).and_then(|file| {
                            let tests = &owner.tests.state;
                            let test = tests.gutter_tests_on_row(file, index).first()?;
                            Some(tests.gutter_status(file, test))
                        })
                    },
                    breakpoint: breakpoints
                        .filter(|_| !continuation)
                        .and_then(|lines| lines.at(index))
                        .map(|line| {
                            (
                                breakpoint_look(
                                    line.enabled,
                                    verification.map(|(verified, _, _)| verified),
                                ),
                                line.options.kind(),
                            )
                        }),
                    breakpoint_tooltip: verification.and_then(|(_, resolved, message)| {
                        match (resolved, message) {
                            (Some(line), Some(message)) => {
                                Some(format!("{message} (Breakpoint resolved to line {line})"))
                            }
                            (Some(line), None) => {
                                Some(format!("Breakpoint resolved to line {line}"))
                            }
                            (None, message) => message.map(str::to_owned),
                        }
                    }),
                    paused: !continuation && paused_row == Some(index),
                    change: change_markers.and_then(|markers| {
                        let mut change =
                            changes::row_change(markers, index, fold.map(|_| after_header()))?;
                        change.selected =
                            owner
                                .git
                                .marker_selection
                                .as_ref()
                                .is_some_and(|(doc, rows)| {
                                    *doc == self.document
                                        && (change.marker.touches_hunk(rows)
                                            || markers
                                                .hidden_in(index + 1..change.represented_rows.end)
                                                .any(|marker| marker.touches_hunk(rows)))
                                });
                        Some(change)
                    }),
                    row: Row {
                        diagnostics: if ends_line {
                            std::mem::take(&mut diagnostics_by_line[source.ordinal])
                        } else {
                            row_diagnostics.clone()
                        },
                        index,
                        start,
                        len,
                        parts,
                        number: shape(
                            (index + 1).to_string(),
                            line_number_ink(index, caret_row, a),
                            a,
                            window,
                        ),
                        inlays: row_inlays,
                    },
                    continuation,
                    slice: source.slice.map(|slice| slice.bytes),
                    ends_line,
                    coverage: coverage.and_then(|entry| {
                        entry
                            .coverage
                            .line_state(u32::try_from(index).ok()?.checked_add(1)?)
                    }),
                }
            })
            .collect::<Vec<_>>();
        let fold_viewport = crate::state::measurement::fold_work().and_then(|_| {
            let map = map.as_ref()?;
            let first_row = (v.y / line_height).floor() as usize;
            let last_row = ((v.y + v.height) / line_height).ceil() as usize;
            Some(crate::state::measurement::FoldViewport {
                revision: crate::state::measurement::FoldRevision {
                    document: self.document,
                    version: self.version.0,
                    generation: map.generation(),
                },
                first_row,
                folded_header: rows.iter().any(|row| {
                    (first_row..last_row).contains(&row.display) && row.header.is_some()
                }),
            })
        });
        let ranges = sticky::syntax_ranges(&rows, &sticky);
        let mark_height = s.metric.scrollbar_mark_height;
        let lane_height = (v.height - s.metric.scrollbar_inset * 2.).max(0.);
        let marks = if let Some(wrap) = &wrap {
            wrap::marks(
                self,
                owner,
                wrap,
                map.as_ref().map_or(0, DisplayMapSnapshot::generation),
                lane_height,
                mark_height,
            )
        } else if let Some(map) = &map {
            let mut cache = owner.problems.borrow_mut();
            if self.usages.preview.is_none() && map.is_empty() {
                cache.marks(
                    self.document,
                    &self.diagnostics,
                    &self.buffer,
                    lane_height,
                    mark_height,
                )
            } else {
                cache.display_marks(
                    self.document,
                    &self.diagnostics,
                    &self.buffer,
                    display_map,
                    (self.version.0, self.version.1, map.generation()),
                    lane_height,
                    mark_height,
                )
            }
            .to_vec()
        } else {
            Vec::new()
        };
        let top = s.space.step_1;
        self.guides = doc
            .filter(|_| owner.editor_aids_enabled && owner.settings.indent_guides)
            .map(|doc| {
                guides::Snapshot::new(
                    doc,
                    &owner.settings,
                    &self.buffer,
                    self.version,
                    &rows,
                    caret_row,
                    cell,
                )
            });
        if let Some(map) = wrap.as_deref() {
            v.top_text = Some(crate::state::wrap::top_anchor(
                map,
                &self.buffer,
                v.y,
                line_height,
            ));
        } else {
            pane::record_top(&mut v, &self.buffer, display_map, line_height, display_rows);
        }
        drop(v);
        let mut row_offset = 0;
        let mut runs = buffer_runs
            .into_iter()
            .map(|run| {
                let first = row_offset;
                row_offset += if wrap.is_some() {
                    rows[first..].partition_point(|row| row.index < run.end)
                } else {
                    run.len()
                };
                let end_byte = if run.end == self.buffer.line_count() {
                    // Include zero-width marks at EOF in this half-open window.
                    self.buffer.len_bytes() + 1
                } else {
                    self.buffer.line_to_byte(run.end)
                };
                PaintRun {
                    rows: first..row_offset,
                    bytes: self.buffer.line_to_byte(run.start)..end_byte,
                    snippet: VisibleSnippet::default(),
                }
            })
            .collect::<Vec<_>>();
        if let Some(session) = self
            .owner
            .read(cx)
            .documents
            .get(self.document)
            .and_then(|doc| doc.snippet.as_ref().or_else(|| doc.tag_mirror()))
        {
            let snippets = session.paint_ranges_in_runs(
                runs.iter().map(|run| run.bytes.clone()),
                self.usages.preview.as_ref(),
            );
            for (run, snippet) in runs.iter_mut().zip(snippets) {
                run.snippet = snippet;
            }
        }
        let coloured = self
            .owner
            .read(cx)
            .documents
            .get(self.document)
            .is_some_and(|doc| self.marked.is_none() && doc.syntax.ready(self.version.0, &ranges));
        if self.usages.preview.is_none() {
            let revealed = map.and_then(|snapshot| snapshot.reveal);
            self.owner.update(cx, |this, cx| {
                let (header_windows, ranges) =
                    this.pane_windows(self.pane, self.document, header_windows, ranges);
                if self.primary
                    && let Some(find) = &this.find
                {
                    find.reveal_current.set(false);
                }
                if let Some(reveal) = revealed
                    && let Some(doc) = this.documents.get_mut(self.document)
                {
                    doc.view_folds_mut(self.pane).apply_reveal(&reveal);
                }
                if let Some(doc) = this.documents.get_mut(self.document) {
                    doc.syntax.set_header_windows(header_windows);
                }
                this.request_syntax(self.document, ranges, cx);
                this.inlay_viewport(
                    self.document,
                    rows.first()
                        .map(|row| row.index)
                        .zip(rows.last().map(|row| row.index)),
                    cx,
                );
            });
        }
        #[cfg(test)]
        {
            display_tests::observe_layout(&rows, gutter);
            crate::soft_wrap_tests::observe_rows(self.pane, || {
                rows.iter()
                    .map(|row| crate::soft_wrap_tests::PaintedRow {
                        index: row.index,
                        display: row.display,
                        continuation: row.continuation,
                        bytes: wrap::row_bytes(row, &self.buffer),
                        right: row.x_for_byte(row.len),
                        placeholder: row.header.is_some(),
                    })
                    .collect()
            });
            crate::editor_groups_tests::observe_rows(self.pane, || {
                rows.iter()
                    .map(|row| {
                        row.parts
                            .iter()
                            .map(|part| part.text.text.as_ref())
                            .collect()
                    })
                    .collect()
            });
        }
        Layout {
            rows,
            fold_viewport,
            runs,
            marks,
            caret_display,
            hitbox: window.insert_hitbox(bounds, HitboxBehavior::Normal),
            lanes,
            line_height,
            top,
            coloured,
            match_min_width,
            navigation,
            code_vision: self.layout_code_vision(
                &lens_rows,
                bounds,
                gutter,
                top,
                sticky.len(),
                line_height,
                window,
                cx,
            ),
            sticky,
            annotate_hitbox,
            lens_rows,
        }
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        layout: &mut Layout,
        window: &mut Window,
        cx: &mut App,
    ) {
        let annotate_width = layout
            .annotate_hitbox
            .as_ref()
            .map_or(Pixels::ZERO, |hitbox| hitbox.bounds.size.width);
        let (annotate_bounds, bounds) = annotate::split(bounds, annotate_width);
        let mut annotation_cells = Vec::new();
        let mut diagnostic_targets = Vec::new();
        let mut breakpoint_tooltips = Vec::new();
        let mut bookmark_tooltips = Vec::new();
        cx.update_global::<ThemeAdapter, _>(|a, cx| {
            let a = a.for_view_mode(self.owner.read(cx).view_mode.mode());
            let s = &a.scales;
            let c = &a.theme.color;
            let v = self.viewport.borrow();
            let (scroll_x, scroll_y) = (v.x, v.y);
            let selection = self.selections.selections[0];
            let range = selection.range();
            let multi_line =
                self.buffer.byte_to_line(range.start) != self.buffer.byte_to_line(range.end);
            let origin = bounds.origin;
            let text_left = origin.x + length(layout.lanes.width);
            #[cfg(test)]
            if self.primary {
                crate::annotate_tests::observe_bounds(
                    annotate_bounds,
                    layout.hitbox.bounds,
                    bounds,
                    &layout.lanes,
                );
            }
            annotation_cells = self.paint_annotations(annotate_bounds, layout, a, window, cx);
            let clip = sticky::clip(layout, bounds);
            window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
                if !multi_line && v.visible.contains(&layout.caret_display) {
                    let row = layout.caret_display;
                    window.paint_quad(fill(
                        Bounds::new(
                            point(
                                origin.x,
                                origin.y
                                    + length(
                                        layout.top + row as f32 * layout.line_height - scroll_y,
                                    ),
                            ),
                            size(bounds.size.width, length(layout.line_height)),
                        ),
                        color(c.editor_current_line),
                    ));
                }
                if let Some(row) = layout.rows.iter().find(|row| row.paused) {
                    window.paint_quad(fill(
                        Bounds::new(
                            point(
                                origin.x,
                                origin.y
                                    + length(
                                        layout.top + row.display as f32 * layout.line_height
                                            - scroll_y,
                                    ),
                            ),
                            size(bounds.size.width, length(layout.line_height)),
                        ),
                        color(c.editor_paused_line),
                    ));
                }
                let text_bounds = Bounds::new(
                    point(text_left, origin.y),
                    size(
                        (bounds.size.width - length(layout.lanes.width))
                            .max(length(s.space.step_0)),
                        bounds.size.height,
                    ),
                );
                window.with_content_mask(
                    Some(ContentMask {
                        bounds: text_bounds,
                    }),
                    |window| {
                        let bounds_for = |range: &Range<usize>, row: &DisplayRow| {
                            find_bounds(range, row, &self.buffer, &v, layout, bounds, text_left)
                        };
                        let viewport_bytes = layout.runs.first().map_or(0, |run| run.bytes.start)
                            ..layout.runs.last().map_or(0, |run| run.bytes.end);
                        let visible = visible_selections(&self.selections, viewport_bytes);
                        let column_selection = column::block_for_element(self, cx).is_some();
                        for run in &layout.runs {
                            let rows = &layout.rows[run.rows.clone()];
                            let bytes = run.bytes.clone();
                            if let Some(highlight) = &self.postfix_expression {
                                for (range, row) in find_row_ranges(
                                    std::slice::from_ref(highlight),
                                    rows,
                                    &self.buffer,
                                ) {
                                    if let Some(rect) = bounds_for(range, row) {
                                        window.paint_quad(fill(
                                            rect,
                                            color(c.editor_selection_secondary),
                                        ));
                                    }
                                }
                            }
                            let find = self.find.as_ref().map(|find| find.visible(bytes.clone()));
                            if let Some(find) = &find {
                                for (range, row) in find_row_ranges(&find.scope, rows, &self.buffer)
                                {
                                    if let Some(rect) = bounds_for(range, row) {
                                        window.paint_quad(fill(rect, color(c.editor_find_scope)));
                                    }
                                }
                            }
                            let usages = self.usages.visible(bytes.clone());
                            for (range, kind, row) in usage_row_ranges(&usages, rows, &self.buffer)
                            {
                                if let Some(rect) = bounds_for(range, row) {
                                    let ink = match kind {
                                        tempest_lsp::highlight::Kind::Write => c.editor_usage_write,
                                        _ => c.editor_usage_read,
                                    };
                                    window.paint_quad(quad(
                                        rect,
                                        length(s.radius.xs),
                                        color(ink),
                                        length(s.space.step_0),
                                        color(ink),
                                        BorderStyle::Solid,
                                    ));
                                }
                            }
                            for (range, row) in
                                find_row_ranges(&run.snippet.fills, rows, &self.buffer)
                            {
                                if let Some(rect) = bounds_for(range, row) {
                                    window.paint_quad(fill(
                                        rect,
                                        color(c.editor_snippet_placeholder),
                                    ));
                                }
                            }
                            if let Some(find) = &find {
                                for (range, row) in
                                    find_row_ranges(&find.ranges, rows, &self.buffer)
                                {
                                    if find.current.as_ref() == Some(range) {
                                        continue;
                                    }
                                    if let Some(rect) = bounds_for(range, row) {
                                        window.paint_quad(fill(rect, color(c.editor_find_match)));
                                    }
                                }
                                if let Some(current) = &find.current {
                                    for (_, row) in find_row_ranges(
                                        std::slice::from_ref(current),
                                        rows,
                                        &self.buffer,
                                    ) {
                                        if let Some(rect) = bounds_for(current, row) {
                                            window.paint_quad(fill(
                                                rect,
                                                color(c.editor_find_match_current),
                                            ));
                                        }
                                    }
                                }
                            }
                            let occurrences =
                                self.occurrences.as_ref().map_or_else(Vec::new, |session| {
                                    session.visible_matches(&self.buffer, bytes, &self.selections)
                                });
                            let boxes = occurrences.into_iter().map(|range| {
                                (
                                    range,
                                    c.editor_occurrence,
                                    s.border.hairline,
                                    c.editor_occurrence_border,
                                )
                            });
                            let selections = visible
                                .iter()
                                .filter(|(_, selected)| !column_selection || !selected.is_empty())
                                .map(|&(primary, selected)| {
                                    (
                                        selected.range(),
                                        match (primary, self.focused) {
                                            (true, true) => c.editor_selection,
                                            (true, false) => c.editor_selection_inactive,
                                            (false, true) => c.editor_selection_secondary,
                                            (false, false) => c.editor_selection_secondary_inactive,
                                        },
                                        s.space.step_0,
                                        c.editor_selection,
                                    )
                                });
                            for (range, background, border_width, border_color) in
                                boxes.chain(selections)
                            {
                                for row in rows {
                                    let y = origin.y
                                        + length(
                                            layout.top + row.display as f32 * layout.line_height
                                                - scroll_y,
                                        );
                                    let x = text_left - length(scroll_x);
                                    let bytes = wrap::row_bytes(row, &self.buffer);
                                    if range.start < bytes.end && range.end > bytes.start {
                                        let left = length(row.x_for_byte(
                                            range.start.saturating_sub(row.start).min(row.len),
                                        ));
                                        let right = if (!row.ends_line && range.end > bytes.end)
                                            || (range.end >= bytes.end
                                                && row.index + 1 < self.buffer.line_count()
                                                && row.ends_line)
                                        {
                                            length(v.width + scroll_x)
                                        } else {
                                            length(row.x_for_byte(
                                                range.end.saturating_sub(row.start).min(row.len),
                                            ))
                                        };
                                        window.paint_quad(quad(
                                            Bounds::new(
                                                point(x + left, y),
                                                size(
                                                    (right - left).max(length(s.border.indicator)),
                                                    length(layout.line_height),
                                                ),
                                            ),
                                            length(s.radius.xs),
                                            color(background),
                                            length(border_width),
                                            color(border_color),
                                            BorderStyle::Solid,
                                        ));
                                    }
                                }
                            }
                            for (range, row) in
                                find_row_ranges(&run.snippet.active, rows, &self.buffer)
                            {
                                if let Some(rect) = bounds_for(range, row) {
                                    window.paint_quad(
                                        outline(
                                            rect,
                                            color(c.editor_snippet_placeholder_active),
                                            BorderStyle::Solid,
                                        )
                                        .border_widths(length(s.border.hairline)),
                                    );
                                }
                            }
                            if let Some(find) = &find
                                && let Some(current) = &find.current
                            {
                                for (_, row) in find_row_ranges(
                                    std::slice::from_ref(current),
                                    rows,
                                    &self.buffer,
                                ) {
                                    if let Some(rect) = bounds_for(current, row) {
                                        window.paint_quad(
                                            outline(
                                                rect,
                                                color(c.editor_find_match_current_border),
                                                BorderStyle::Solid,
                                            )
                                            .border_widths(length(s.border.hairline))
                                            .corner_radii(length(s.radius.xs)),
                                        );
                                    }
                                }
                            }
                        }
                        if let Some(guides) = &self.guides {
                            guides::paint(layout, guides, text_bounds.origin, &v, a, window);
                        }
                        for row in &layout.rows {
                            let y = origin.y
                                + length(
                                    layout.top + row.display as f32 * layout.line_height - scroll_y,
                                );
                            let x = text_left - length(scroll_x);
                            #[cfg(test)]
                            crate::sticky_lines_tests::observe_text(
                                self.pane, row.index, y, window,
                            );
                            inlays::paint(
                                &row.inlays,
                                point(x, y),
                                layout.line_height,
                                a,
                                window,
                                cx,
                            );
                            for part in &row.parts {
                                part.text
                                    .paint(
                                        point(x + length(part.x), y),
                                        length(layout.line_height),
                                        TextAlign::Left,
                                        None,
                                        window,
                                        cx,
                                    )
                                    .expect("editor glyph paint");
                            }
                            if let Some(header) = &row.header {
                                header.paint(point(x, y), row.hidden_severity, a, window, cx);
                            }
                            diagnostic_targets.extend(diagnostics::paint_row(
                                row,
                                &row.diagnostics,
                                diagnostics::Geometry {
                                    document: self.document,
                                    version: self.version.0,
                                    origin: point(x, y),
                                    clip: text_bounds,
                                },
                                a,
                                window,
                            ));
                            for mark in self.marked.iter().chain(&self.marked_more) {
                                let start =
                                    mark.start.max(wrap::row_bytes(row, &self.buffer).start);
                                let end = mark.end.min(row.start + row.len);
                                if start < end {
                                    let left = row.x_for_byte(start - row.start);
                                    let right = row.x_for_byte(end - row.start);
                                    window.paint_quad(fill(
                                        Bounds::new(
                                            point(
                                                x + length(left),
                                                y + length(layout.line_height - s.border.hairline),
                                            ),
                                            size(length(right - left), length(s.border.hairline)),
                                        ),
                                        color(c.text_primary),
                                    ));
                                }
                            }
                        }
                        self.paint_inline_author(layout, text_bounds, a, window, cx);
                        self.paint_inline_values(layout, text_bounds, a, window, cx);
                        if self.focused && self.caret_visible {
                            let virtual_carets = column::VirtualCarets::new(
                                column::block_for_element(self, cx),
                                a,
                                window,
                            );
                            for &(primary, selected) in &visible {
                                let affinity = layout.navigation.as_ref().map_or_else(
                                    Default::default,
                                    |nav| {
                                        let index = if primary {
                                            0
                                        } else {
                                            1 + nav.selections().selections[1..]
                                                .binary_search_by_key(
                                                    &selected.range().start,
                                                    |sel| sel.range().start,
                                                )
                                                .expect(
                                                    "visible secondary selection has navigation",
                                                )
                                        };
                                        nav.affinity(index)
                                    },
                                );
                                if let Some(row) = wrap::caret_row(
                                    &layout.rows,
                                    &self.buffer,
                                    selected.head,
                                    affinity,
                                ) {
                                    let offset = virtual_carets
                                        .as_ref()
                                        .map_or(0.0, |carets| carets.offset(selected, primary));
                                    let caret =
                                        length(row.x_for_byte(selected.head - row.start) + offset);
                                    window.paint_quad(fill(
                                        Bounds::new(
                                            point(
                                                text_left - length(scroll_x) + caret,
                                                origin.y
                                                    + length(
                                                        layout.top
                                                            + row.display as f32
                                                                * layout.line_height
                                                            - scroll_y,
                                                    ),
                                            ),
                                            size(
                                                length(s.border.indicator),
                                                length(layout.line_height),
                                            ),
                                        ),
                                        color(if primary {
                                            c.editor_caret
                                        } else {
                                            c.editor_caret_secondary
                                        }),
                                    ));
                                }
                            }
                        }
                    },
                );
                for row in &layout.rows {
                    let y = origin.y
                        + length(layout.top + row.display as f32 * layout.line_height - scroll_y);
                    if !row.continuation {
                        diagnostics::paint_marker(
                            &row.diagnostics,
                            row.hidden_severity,
                            point(origin.x, y),
                            a,
                            window,
                            #[cfg(test)]
                            row.index,
                        );
                    }
                    let strip = chevron_strip(origin.x + length(layout.lanes.fold.end), y, a);
                    if let Some(change) = row
                        .change
                        .as_ref()
                        .filter(|_| !layout.lanes.change.is_empty())
                    {
                        changes::paint_change(
                            change,
                            strip,
                            layout.lanes.change.end - layout.lanes.change.start,
                            row.index,
                            a,
                            window,
                        );
                    }
                    if let Some(mark) = row.coverage {
                        coverage::paint(
                            mark,
                            coverage::lane_bounds(origin.x, y, layout.line_height, &layout.lanes),
                            row.index,
                            a,
                            window,
                        );
                    }
                    #[cfg(test)]
                    crate::coverage_gutter_tests::observe_text_left(text_left);
                    if row.continuation {
                        continue;
                    }
                    let number_right =
                        text_left - length(layout.lanes.width - layout.lanes.numbers.end);
                    let number_bounds =
                        breakpoints::numbers_bounds(origin.x, y, layout.line_height, &layout.lanes);
                    #[cfg(test)]
                    crate::git_gutter_tests::observe_number(row.index, number_right);
                    #[cfg(test)]
                    crate::breakpoint_gutter_tests::observe_gutter_row(
                        row.index,
                        number_bounds,
                        number_right,
                        strip,
                        text_left,
                        row.chevron.is_some(),
                    );
                    let run_bounds = run_lane::lane_bounds(origin.x, strip, &layout.lanes);
                    #[cfg(test)]
                    if self.primary && !row.continuation {
                        crate::annotate_tests::observe_gutter(
                            row.index,
                            number_bounds,
                            run_bounds,
                            strip,
                            text_left,
                        );
                    }
                    #[cfg(test)]
                    crate::run_lane_tests::observe_row(
                        row.index,
                        crate::run_lane_tests::RowPaint {
                            numbers: number_bounds,
                            number_right,
                            run: run_bounds,
                            fold: strip,
                            text_left,
                            chevron: row.chevron.is_some(),
                            diagnostic: !row.diagnostics.is_empty(),
                            breakpoint: row.breakpoint.is_some(),
                        },
                    );
                    #[cfg(test)]
                    crate::soft_wrap_tests::observe_lanes(
                        row.index,
                        row.display,
                        number_bounds,
                        run_bounds,
                        strip,
                        row.breakpoint.is_some(),
                        row.chevron.is_some(),
                    );
                    if let Some(status) = row.run_status {
                        run_lane::paint_run_icon(status, run_bounds, a, window, cx, row.index);
                    }
                    if !row.paused {
                        #[cfg(test)]
                        crate::soft_wrap_tests::observe_number(self.pane, row.index, row.display);
                        #[cfg(test)]
                        crate::sticky_lines_tests::observe_text(self.pane, row.index, y, window);
                        row.number
                            .paint(
                                point(number_right - row.number.width(), y),
                                length(layout.line_height),
                                TextAlign::Left,
                                None,
                                window,
                                cx,
                            )
                            .expect("gutter paint");
                    }
                    if let Some((look, kind)) = row.breakpoint {
                        let current = !multi_line
                            && v.visible.contains(&layout.caret_display)
                            && row.display == layout.caret_display;
                        let background = color(if row.paused {
                            c.editor_paused_line
                        } else if current {
                            c.editor_current_line
                        } else {
                            c.surface_editor
                        });
                        breakpoints::paint_breakpoint(
                            look,
                            kind,
                            number_bounds,
                            background,
                            a,
                            window,
                            row.index,
                        );
                        if let Some(message) = &row.breakpoint_tooltip {
                            breakpoint_tooltips.push((
                                row.index,
                                message.clone(),
                                number_bounds.intersect(&bounds),
                            ));
                        }
                    }
                    if row.paused {
                        breakpoints::paint_paused_arrow(
                            row.breakpoint.map(|(look, _)| look),
                            number_bounds,
                            a,
                            window,
                            cx,
                            row.index,
                        );
                    }
                    if let Some(mark) = &row.bookmark {
                        let area = bookmarks::paint(
                            mark,
                            &layout.lanes,
                            point(origin.x, y),
                            layout.line_height,
                            a,
                            window,
                            cx,
                        );
                        let anchor = area.intersect(&clip);
                        if !mark.description.is_empty()
                            && anchor.size.width > Pixels::ZERO
                            && anchor.size.height > Pixels::ZERO
                        {
                            bookmark_tooltips.push((row.index, mark.description.clone(), anchor));
                        }
                    }
                    if let Some(chevron) = row.chevron {
                        chevron.paint(
                            strip,
                            row.index,
                            layout.hitbox.is_hovered(window)
                                && strip.contains(&window.mouse_position()),
                            a,
                            window,
                            cx,
                        );
                    }
                }
                {
                    let marks = &layout.marks;
                    // Higher severities paint last, so they keep the pixels that marks share.
                    use crate::state::diagnostics::Severity;
                    for mark in [
                        Severity::Hint,
                        Severity::Info,
                        Severity::Warning,
                        Severity::Error,
                    ]
                    .into_iter()
                    .flat_map(|severity| marks.iter().filter(move |m| m.severity == severity))
                    {
                        window.paint_quad(fill(
                            Bounds::new(
                                origin
                                    + point(
                                        length(
                                            f32::from(bounds.size.width)
                                                - s.metric.scrollbar_inset
                                                - s.metric.scrollbar_mark_width,
                                        ),
                                        length(layout.top + s.metric.scrollbar_inset + mark.y),
                                    ),
                                size(
                                    length(s.metric.scrollbar_mark_width),
                                    length(s.metric.scrollbar_mark_height),
                                ),
                            ),
                            color(mark.severity.color(c)),
                        ));
                    }
                }
                if v.hovered || v.scrolling {
                    let inset = s.metric.scrollbar_inset;
                    let thickness = s.metric.scrollbar_width - inset;
                    let ink = color(if v.hovered {
                        c.scrollbar_thumb_hover
                    } else {
                        c.scrollbar_thumb
                    });
                    for vertical in [true, false] {
                        let (viewport, content, offset) = if vertical {
                            (v.height, v.content_height, v.y)
                        } else {
                            (v.width, v.content_width, v.x)
                        };
                        if content <= viewport || viewport <= 0. {
                            continue;
                        }
                        let track = viewport - inset * 2.;
                        let thumb = (track * viewport / content).max(thickness).min(track);
                        let position = (track - thumb) * offset / (content - viewport);
                        let (x, y, w, h) = if vertical {
                            (
                                f32::from(bounds.size.width) - inset - thickness,
                                layout.top + inset + position,
                                thickness,
                                thumb,
                            )
                        } else {
                            (
                                layout.lanes.width + inset + position,
                                f32::from(bounds.size.height) - inset - thickness,
                                thumb,
                                thickness,
                            )
                        };
                        window.paint_quad(quad(
                            Bounds::new(
                                origin + point(length(x), length(y)),
                                size(length(w), length(h)),
                            ),
                            length(s.radius.full),
                            ink,
                            length(s.space.step_0),
                            ink,
                            BorderStyle::Solid,
                        ));
                    }
                }
                self.paint_code_vision(
                    layout, bounds, text_left, scroll_x, scroll_y, a, window, cx,
                );
                sticky::paint(
                    layout,
                    bounds,
                    scroll_x,
                    a,
                    window,
                    cx,
                    #[cfg(test)]
                    self.pane,
                );
            });
            drop(v);
        });
        for (row, description, anchor) in bookmark_tooltips {
            self.owner.read(cx).tooltips.anchor_bounds(
                bookmarks::tooltip_id(self.pane, row),
                crate::state::tooltip::Content::Text(description),
                anchor,
            );
        }
        if self.primary {
            self.owner.update(cx, |this, _| {
                this.input.bounds = Some((self.document, bounds));
                this.diagnostic_targets = diagnostic_targets;
                for (row, message, bounds) in breakpoint_tooltips {
                    this.tooltips.anchor_bounds(
                        format!("breakpoint-row-{row}"),
                        crate::state::tooltip::Content::Text(message),
                        bounds,
                    );
                }
            });
        }
        if self.primary && self.focused {
            let focus = self.owner.read(cx).focus_handle.clone();
            window.handle_input(
                &focus,
                ElementInputHandler::new(bounds, self.owner.clone()),
                cx,
            );
        }
        let document = self.document;
        let at = crate::measurement::now();
        crate::measurement::record(|m| {
            if let Some(stamp) = layout.fold_viewport {
                m.fold_painted(stamp, at);
            }
            m.text_drawn(document, at);
            if layout.coloured {
                m.syntax_drawn(document, at);
            }
            m.edit_painted(
                crate::state::measurement::Target::Document(
                    document,
                    self.version.0,
                    self.version.1,
                ),
                at,
            );
            if self.primary
                && let Some(run) = &mut m.editor_view
            {
                let viewport = self.viewport.borrow();
                run.painted(
                    crate::state::measurement::EditorViewPaint {
                        document,
                        version: self.version.0,
                        scroll: viewport.y,
                        wrap_width: viewport.wrap.as_ref().map(|wrap| wrap.key().width),
                        guides: self.guides.is_some(),
                        sticky: !layout.sticky.is_empty(),
                    },
                    at,
                );
            }
        });
        let owner = self.owner.clone();
        let hitbox = layout.hitbox.clone();
        let line_height = layout.line_height;
        let viewport = self.viewport.clone();
        let annotate_hitbox = layout.annotate_hitbox.clone();
        window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
            let hitbox = if annotate_hitbox
                .as_ref()
                .is_some_and(|hitbox| hitbox.is_hovered(window))
            {
                annotate_hitbox.as_ref().unwrap()
            } else {
                &hitbox
            };
            if phase == DispatchPhase::Bubble && hitbox.is_hovered(window) {
                let delta = match event.delta {
                    ScrollDelta::Pixels(p) => p,
                    ScrollDelta::Lines(p) => {
                        point(length(p.x * line_height), length(p.y * line_height))
                    }
                };
                owner.update(cx, |this, cx| {
                    if this.dialog.is_some() || this.menu.is_some() {
                        return;
                    }
                    this.diagnostic_hover.hide_on_scroll();
                    this.hover_annotation(document, None, cx);
                    let mut v = viewport.borrow_mut();
                    let (x, y) = (v.x - f32::from(delta.x), v.y - f32::from(delta.y));
                    v.scroll_to(x, y);
                    v.scrolling = event.touch_phase != TouchPhase::Ended;
                    cx.notify();
                });
                cx.stop_propagation();
            }
        });
        let owner = self.owner.clone();
        let hitbox = layout.hitbox.clone();
        let rows = layout.rows.clone();
        let viewport = self.viewport.clone();
        let document = self.document;
        let gutter = layout.lanes.width;
        let lanes = layout.lanes.clone();
        let top = layout.top;
        let pane = self.pane;
        let version = self.version.0;
        let painted_buffer = self.buffer.clone();
        let sticky_targets = layout
            .sticky
            .iter()
            .map(|row| (row.byte, row.display))
            .collect::<Vec<_>>();
        let annotate_hitbox = layout.annotate_hitbox.clone();
        let click_cells = annotation_cells.clone();
        let lens_rows = std::mem::take(&mut layout.lens_rows);
        let drag_lens_rows = lens_rows.clone();
        let vision_hits = std::mem::take(&mut layout.code_vision.hits);
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble
                && event.position.x < bounds.origin.x
                && matches!(event.button, MouseButton::Left | MouseButton::Right)
                && annotate_hitbox
                    .as_ref()
                    .is_some_and(|hitbox| hitbox.is_hovered(window))
            {
                owner.update(cx, |this, cx| {
                    this.focus_editor_group(pane, window, cx);
                    if this.dialog.is_some()
                        || this.menu.is_some()
                        || this.documents.active != Some(document)
                    {
                        return;
                    }
                    let cell = annotate::hit(&click_cells, event.position);
                    if event.button == MouseButton::Right || event.modifiers.control {
                        if cell.is_none() {
                            this.hover_annotation(document, None, cx);
                            this.focus_editor(window, cx);
                            this.request_editor_menu_at(None, event.position, cx);
                            return;
                        }
                        let byte = cell.map_or(0, |cell| {
                            this.documents
                                .active()
                                .unwrap()
                                .buffer
                                .as_ref()
                                .map_or(0, |buffer| buffer.line_to_byte(cell.line))
                        });
                        this.hover_annotation(document, None, cx);
                        this.focus_editor(window, cx);
                        this.request_editor_menu(byte, event.position, cx);
                    } else if event.modifiers == Modifiers::default()
                        && let Some(cell) = cell
                        && let Some(doc) = this
                            .documents
                            .get(document)
                            .filter(|doc| doc.version == version)
                        && this.composition().is_none()
                        && let Some((commit, _)) =
                            doc.annotate.ready().and_then(|rows| rows.commit(cell.line))
                        && !commit.uncommitted
                    {
                        let oid = commit.oid.clone();
                        this.hover_annotation(document, None, cx);
                        this.open_commit_in_log(oid, window, cx);
                    }
                });
                cx.stop_propagation();
                return;
            }
            if phase != DispatchPhase::Bubble
                || !matches!(event.button, MouseButton::Left | MouseButton::Right)
                || !hitbox.is_hovered(window)
            {
                return;
            }
            if lanes
                .bookmark
                .contains(&f32::from(event.position.x - bounds.origin.x))
            {
                cx.stop_propagation();
                return;
            }
            if event.button == MouseButton::Left
                && let Some(index) = sticky::hit(
                    bounds,
                    top,
                    line_height,
                    sticky_targets.len(),
                    event.position,
                )
            {
                let (byte, display) = sticky_targets[index];
                owner.update(cx, |this, cx| {
                    this.focus_editor_group(pane, window, cx);
                    if this.dialog.is_some()
                        || this.menu.is_some()
                        || this.documents.active != Some(document)
                        || this.documents.groups.focused() != pane
                    {
                        return;
                    }
                    this.flush_pending_command(cx);
                    this.commit_composition();
                    let doc = this.documents.active().unwrap();
                    let buffer = doc.buffer.as_ref().unwrap();
                    let byte = if version == doc.version {
                        byte
                    } else if let Some(byte) = doc.completion.log.map_anchor(byte, version) {
                        byte
                    } else {
                        return;
                    };
                    let byte = buffer.line_to_byte(buffer.byte_to_line(byte));
                    this.focus_editor(window, cx);
                    this.select_at(byte, false, false, cx);
                    let mut v = viewport.borrow_mut();
                    let x = v.x;
                    v.scroll_to(x, display as f32 * line_height);
                    v.last_head = Some(byte);
                    v.reveal_caret = false;
                    v.top_inset = 0.;
                    v.sticky.jump = Some(byte);
                    window.notify_text_input_changed(&this.focus_handle);
                });
                cx.stop_propagation();
                return;
            }
            if event.button == MouseButton::Left
                && event.modifiers == Modifiers::default()
                && let Some(hit) = vision_hits.iter().find(|hit| hit.hitbox.is_hovered(window))
            {
                owner.update(cx, |this, cx| this.open_code_vision(hit, window, cx));
                cx.stop_propagation();
                return;
            }
            let v = viewport.borrow();
            let y = f32::from(event.position.y - bounds.origin.y) - top + v.y;
            let row = (y.max(0.) / line_height).floor() as usize;
            if y >= 0.
                && lens_rows
                    .binary_search_by_key(&row, |&(display, _)| display)
                    .is_ok()
            {
                cx.stop_propagation();
                return;
            }
            let Some(row) = rows.iter().min_by_key(|r| r.display.abs_diff(row)) else {
                return;
            };
            let gutter_x = f32::from(event.position.x - bounds.origin.x);
            let x = gutter_x - gutter + v.x;
            let row_top = bounds.origin.y + length(top + row.display as f32 * line_height - v.y);
            let within_row =
                y >= row.display as f32 * line_height && y < (row.display + 1) as f32 * line_height;
            let strip = chevron_strip(
                bounds.origin.x + length(lanes.fold.end),
                row_top,
                cx.global::<ThemeAdapter>(),
            );
            let coverage_target = event.button == MouseButton::Left
                && event.modifiers == Modifiers::default()
                && within_row
                && row.coverage.is_some()
                && lanes.hits(false).coverage.contains(&gutter_x);
            let strip = Bounds::new(strip.origin, size(strip.size.width, length(line_height)));
            let run_target = event.button == MouseButton::Left
                && event.modifiers == Modifiers::default()
                && within_row
                && row.run_status.is_some()
                && lanes.run.contains(&gutter_x);
            let hits_breakpoint_disc = row.breakpoint.is_some()
                && breakpoints::disc_bounds(
                    breakpoints::numbers_bounds(bounds.origin.x, row_top, line_height, &lanes),
                    cx.global::<ThemeAdapter>(),
                )
                .contains(&event.position);
            let change_target = event.button == MouseButton::Left
                && event.modifiers == Modifiers::default()
                && within_row
                && !hits_breakpoint_disc
                && lanes.hits(row.change.is_some()).change.contains(&gutter_x);
            let fold_target = event.button == MouseButton::Left
                && !event.modifiers.control
                && within_row
                && (row.chevron.is_some() && strip.contains(&event.position)
                    || row.header.as_ref().is_some_and(|header| {
                        header
                            .placeholder
                            .contains(&point(length(x), event.position.y - row_top))
                    }));
            let breakpoint_target = event.button == MouseButton::Left
                && (event.modifiers == Modifiers::default() || event.modifiers == Modifiers::alt())
                && within_row
                && !row.continuation
                && (hits_breakpoint_disc
                    || lanes
                        .hits(!event.modifiers.alt && row.change.is_some())
                        .breakpoint
                        .contains(&gutter_x));
            let edit_breakpoint_target = hits_breakpoint_disc
                && (event.button == MouseButton::Right || event.modifiers.control);
            let logpoint_target = event.button == MouseButton::Left
                && event.modifiers == Modifiers::shift()
                && within_row
                && !row.continuation
                && (hits_breakpoint_disc
                    || lanes
                        .hits(row.change.is_some())
                        .breakpoint
                        .contains(&gutter_x));
            let byte = row.hit_test(x);
            drop(v);
            owner.update(cx, |this, cx| {
                this.focus_editor_group(pane, window, cx);
                if this.dialog.is_some()
                    || this.menu.is_some()
                    || this.documents.active != Some(document)
                    || this.documents.groups.focused() != pane
                {
                    return;
                }
                if run_target {
                    this.flush_pending_command(cx);
                    this.commit_composition();
                    let bounds =
                        this.fold_press_bounds(row, row_top, event.position, bounds, window, cx);
                    this.run_press_at(event.position, bounds, window, cx);
                    window.notify_text_input_changed(&this.focus_handle);
                    return;
                }
                if coverage_target {
                    this.focus_editor(window, cx);
                    this.open_coverage_mark(
                        row.index,
                        coverage::lane_bounds(bounds.left(), row_top, line_height, &lanes),
                        cx,
                    );
                    return;
                }
                if change_target {
                    this.flush_pending_command(cx);
                    this.commit_composition();
                    let bounds =
                        this.fold_press_bounds(row, row_top, event.position, bounds, window, cx);
                    this.change_press_at(event.position, bounds, window, cx);
                    window.notify_text_input_changed(&this.focus_handle);
                    return;
                }
                if fold_target {
                    this.flush_pending_command(cx);
                    this.commit_composition();
                    this.fold_press_at(event.position, bounds, window, cx);
                    window.notify_text_input_changed(&this.focus_handle);
                    return;
                }
                if breakpoint_target && this.can_toggle_breakpoint() {
                    this.flush_pending_command(cx);
                    this.commit_composition();
                    let bounds =
                        this.fold_press_bounds(row, row_top, event.position, bounds, window, cx);
                    this.breakpoint_press_at(
                        event.position,
                        bounds,
                        event.modifiers.alt,
                        window,
                        cx,
                    );
                    window.notify_text_input_changed(&this.focus_handle);
                    return;
                }
                if edit_breakpoint_target {
                    this.flush_pending_command(cx);
                    this.commit_composition();
                    let bounds =
                        this.fold_press_bounds(row, row_top, event.position, bounds, window, cx);
                    this.edit_breakpoint_press_at(event.position, bounds, false, window, cx);
                    return;
                }
                if logpoint_target
                    && this.can_toggle_breakpoint()
                    && this.supports_logpoint_gesture()
                {
                    this.flush_pending_command(cx);
                    this.commit_composition();
                    let bounds =
                        this.fold_press_bounds(row, row_top, event.position, bounds, window, cx);
                    this.edit_breakpoint_press_at(event.position, bounds, true, window, cx);
                    return;
                }
                let current = this.documents.active().unwrap();
                // Focusing a sibling may commit marked text in this same buffer.
                let byte = if version != current.version {
                    current
                        .completion
                        .log
                        .map_anchor(byte, version)
                        .unwrap_or(byte)
                } else {
                    byte
                };
                let version = current.version;
                let byte = if this.drain_pending_accept(cx) {
                    this.documents
                        .active()
                        .unwrap()
                        .completion
                        .log
                        .map_anchor(byte, version)
                        .expect("completion drain retains its edit mapping")
                } else {
                    byte
                };
                this.focus_editor(window, cx);
                if event.button == MouseButton::Right || event.modifiers.control {
                    this.request_editor_menu(byte, event.position, cx);
                    return;
                }
                this.input.drag_additive = false;
                let column_x = if event.modifiers.alt
                    || this.documents.active().unwrap().views.extras.column.mode
                {
                    column::wrapped_x(
                        &painted_buffer,
                        row,
                        x,
                        &mut viewport.borrow_mut(),
                        cx.global::<ThemeAdapter>(),
                        window,
                        this.view_mode.mode(),
                    )
                } else {
                    x
                };
                if this.column_press(byte, column_x, event, window, cx) {
                    window.notify_text_input_changed(&this.focus_handle);
                    return;
                }
                this.commit_composition();
                if this.open_color_picker_at(
                    byte,
                    x,
                    row,
                    row_top,
                    event,
                    bounds,
                    &painted_buffer,
                    window,
                    cx,
                ) {
                    return;
                }
                this.select_at(byte, event.modifiers.shift, event.click_count == 2, cx);
                this.record_wrap_hit(row, byte);
                window.notify_text_input_changed(&this.focus_handle);
                if event.modifiers.platform {
                    this.go_to_definition(cx);
                } else {
                    this.input.drag = Some(document);
                }
                cx.notify();
            });
            cx.stop_propagation();
        });
        let owner = self.owner.clone();
        let viewport = self.viewport.clone();
        let hitbox = layout.hitbox.clone();
        let rows = layout.rows.clone();
        let sticky_count = layout.sticky.len();
        let mut sticky_hover = sticky::hit(
            bounds,
            top,
            line_height,
            sticky_count,
            window.mouse_position(),
        )
        .filter(|_| hitbox.is_hovered(window));
        let annotate_hitbox = layout.annotate_hitbox.clone();
        let has_annotate = self.primary && annotate_hitbox.is_some();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble {
                if has_annotate {
                    let target = annotate_hitbox
                        .as_ref()
                        .filter(|hitbox| hitbox.is_hovered(window))
                        .filter(|_| event.pressed_button.is_none())
                        .and_then(|_| annotate::hit(&annotation_cells, event.position))
                        .filter(|_| owner.read(cx).composition().is_none())
                        .map(|cell| (cell.line, annotate::anchor(cell.rect)));
                    owner.update(cx, |this, cx| this.hover_annotation(document, target, cx));
                }
                let dragging = owner.read(cx).input.drag == Some(document)
                    && owner.read(cx).documents.groups.focused() == pane
                    && event.pressed_button == Some(MouseButton::Left);
                if dragging && !rows.is_empty() {
                    let v = viewport.borrow();
                    let y = f32::from(event.position.y - bounds.origin.y) - top + v.y;
                    let index = (y.max(0.) / line_height).floor() as usize;
                    if y >= 0.
                        && drag_lens_rows
                            .binary_search_by_key(&index, |&(display, _)| display)
                            .is_ok()
                    {
                        return;
                    }
                    let row = rows
                        .iter()
                        .min_by_key(|r| r.display.abs_diff(index))
                        .unwrap();
                    let x = f32::from(event.position.x - bounds.origin.x) - gutter + v.x;
                    let byte = row.hit_test(x);
                    drop(v);
                    owner.update(cx, |this, cx| {
                        if this.editor_focused() && this.documents.active == Some(document) {
                            if !this.column_drag(row, byte, x, window, cx) {
                                this.select_at(byte, true, false, cx);
                                this.record_wrap_hit(row, byte);
                            }
                            window.notify_text_input_changed(&this.focus_handle);
                        }
                    });
                }
                let hovered = hitbox.is_hovered(window);
                let next_hover =
                    sticky::hit(bounds, top, line_height, sticky_count, event.position)
                        .filter(|_| hovered);
                if sticky_hover != next_hover {
                    sticky_hover = next_hover;
                    owner.update(cx, |_, cx| cx.notify());
                }
                if viewport.borrow().hovered != hovered {
                    viewport.borrow_mut().hovered = hovered;
                    viewport.borrow_mut().scrolling = false;
                    owner.update(cx, |_, cx| cx.notify());
                }
            }
        });
        let owner = self.owner.clone();
        window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Bubble {
                owner.update(cx, |this, _| {
                    this.input.drag = None;
                    this.input.drag_additive = false;
                    this.input.column_drag = None;
                });
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use crate::{foundation::Foundation, state::theme::Appearance, theme_adapter::ThemeAdapter};
    use gpui::{TestAppContext, VisualTestContext};
    use tempest_text::SelectionSet;
    #[test]
    fn usage_viewport_maps_only_nearby_marks_with_and_without_composition() {
        use tempest_lsp::highlight::Kind;
        use tempest_text::{Buffer, Change, Transaction};
        let mut marks = crate::state::usages::Usages::default();
        marks.replace(
            (0..20_000)
                .map(|i| (i * 4..i * 4 + 3, Kind::Read))
                .collect(),
        );
        for composing in [true, false] {
            let mut buffer = Buffer::new(&"foo ".repeat(20_000));
            let mut selections = SelectionSet::caret(0);
            let preview = composing.then(|| {
                Transaction::new(
                    vec![Change::new(0..0, "ế")],
                    selections.clone(),
                    selections.clone(),
                )
                .apply(&mut buffer, &mut selections)
                .unwrap()
            });
            let paint = super::UsagePaint {
                marks: marks.clone(),
                preview,
            };
            crate::state::usages::MARK_VISITS.with(|n| n.set(0));
            crate::state::usages::TREE_VISITS.with(|n| n.set(0));
            let visible = paint.visible(79_960..79_980);
            assert_eq!(visible.len(), if composing { 6 } else { 5 });
            let visits = crate::state::usages::MARK_VISITS.with(|n| n.get());
            assert!(
                visits > 0 && visits <= 12,
                "{visits} usage mark visits, composing={composing}"
            );
            // Every node popped from the index counts, leaves and inner nodes
            // alike: two root-to-leaf boundaries of the 32 768-leaf tree, with
            // their siblings, stay within 64, while a linear walk pops 20 000.
            let examined = crate::state::usages::TREE_VISITS.with(|n| n.get());
            assert!(
                examined <= 64,
                "{examined} marks examined by the index, composing={composing}"
            );
        }
        marks.replace(vec![
            (0..100, Kind::Read),
            (10..15, Kind::Write),
            (20..25, Kind::Text),
        ]);
        let paint = super::UsagePaint {
            marks,
            preview: None,
        };
        assert_eq!(*paint.visible(80..90), vec![(0..100, Kind::Read)]);
        let mut marks = crate::state::usages::Usages::default();
        let mut ranges = vec![(0..100_000, Kind::Read)];
        ranges.extend((1..20_000).map(|i| (i * 4..i * 4 + 3, Kind::Write)));
        marks.replace(ranges);
        crate::state::usages::MARK_VISITS.with(|n| n.set(0));
        let paint = super::UsagePaint {
            marks,
            preview: None,
        };
        assert_eq!(paint.visible(90_000..90_010).len(), 1);
        assert_eq!(crate::state::usages::MARK_VISITS.with(|n| n.get()), 1);
    }
    #[test]
    fn every_token_kind_has_a_theme_colour() {
        for appearance in [Appearance::Dark, Appearance::Light] {
            let adapter = ThemeAdapter::new(appearance);
            let entries = adapter.theme.syntax.entries();
            assert_eq!(tempest_syntax::Token::ALL.len(), entries.len());
            for &token in tempest_syntax::Token::ALL {
                let expected = entries
                    .iter()
                    .find(|(name, _)| *name == token.capture())
                    .unwrap()
                    .1;
                let spans = vec![tempest_syntax::Span { range: 0..1, token }];
                let runs = super::code_runs(0..1, &[], &spans, &adapter);
                assert_eq!(runs.len(), 1);
                assert_eq!(runs[0].len, 1);
                assert_eq!(
                    runs[0].color,
                    crate::theme_adapter::color(expected),
                    "{token:?}"
                );
                assert_eq!(runs[0].font.weight, gpui::FontWeight::NORMAL);
                let italic = matches!(
                    token,
                    tempest_syntax::Token::Comment | tempest_syntax::Token::VariableBuiltin
                );
                assert_eq!(
                    runs[0].font.style == gpui::FontStyle::Italic,
                    italic,
                    "{token:?}"
                );
            }
            let (text, tabs) = crate::state::editor::expand_tabs("\tconst x", 4);
            let spans = vec![tempest_syntax::Span {
                range: 1..6,
                token: tempest_syntax::Token::Keyword,
            }];
            let runs = super::code_runs(0..8, &tabs, &spans, &adapter);
            assert_eq!(runs.iter().map(|r| r.len).sum::<usize>(), text.len());
            assert_eq!(runs.iter().map(|r| r.len).collect::<Vec<_>>(), [4, 5, 2]);
        }
    }
    #[gpui::test]
    fn pixel_to_byte_hit_test_with_wide_and_combining_characters(cx: &mut TestAppContext) {
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
            crate::theme_adapter::register_fonts(app);
        });
        let window = cx.add_window(|window, cx| Foundation::new(window, cx));
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        visual.update(|window, app| {
            let a = app.global::<ThemeAdapter>();
            let ink = crate::theme_adapter::color(a.theme.color.text_primary);
            let text = "a界e\u{301}👩‍💻z";
            let row = super::Row {
                diagnostics: Vec::new(),
                index: 0,
                start: 0,
                len: text.len(),
                parts: vec![super::TextSegment {
                    source: 0..text.len(),
                    x: 0.,
                    text: super::shape(text.into(), ink, a, window),
                    tabs: vec![],
                }],
                number: super::shape("1".into(), ink, a, window),
                inlays: Vec::new(),
            };
            for byte in [0, 1, 4, 7, 18, 19] {
                assert_eq!(row.hit_test(row.x_for_byte(byte)), byte, "byte {byte}");
            }
            let start = row.x_for_byte(4);
            let end = row.x_for_byte(7);
            for x in [start + (end - start) * 0.2, start + (end - start) * 0.8] {
                assert!(
                    [4, 7].contains(&row.hit_test(x)),
                    "never land within a combining cluster"
                );
            }
        });
    }
    #[gpui::test]
    fn only_segments_in_the_visible_columns_are_shaped(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("long.js");
        std::fs::write(&path, "0".repeat(1_000_000)).unwrap();
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
            crate::theme_adapter::register_fonts(app);
        });
        super::SHAPED_TEXT.with(|calls| calls.borrow_mut().clear());
        let window = cx.add_window(|window, cx| {
            let mut view = Foundation::new(window, cx);
            view.open_document(path, cx);
            view
        });
        let owner = window.root(cx).unwrap();
        cx.run_until_parked();
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        super::SHAPED_TEXT.with(|calls| {
            let calls = calls.borrow();
            assert!(calls.contains(&1024), "real editor must shape segments");
            assert!(
                calls.iter().all(|len| *len <= 1024),
                "never shape the entire line: {calls:?}"
            );
            assert!(
                calls.len() < 30,
                "only visible columns plus segment overscan"
            );
        });
        owner.update(&mut visual, |view, cx| {
            view.scroll_editor(30_000., 0., cx);
        });
        visual.run_until_parked();
        owner.read_with(&visual, |view, _| {
            let doc = view.documents.active().unwrap();
            let ranges = doc.syntax.desired();
            assert!(!ranges.is_empty());
            assert!(
                ranges.iter().map(|range| range.len()).sum::<usize>() <= 4096,
                "long-line queries follow only the visible segments: {ranges:?}"
            );
            let v = doc.viewport.borrow();
            let index = &v.segments[&0];
            assert_eq!(v.x, 30_000.);
            let visible = index.visible(v.x, v.width);
            assert!(visible.start > 0 && visible.len() <= 4);
        });
        let bounds = visual.debug_bounds("editor-column").unwrap();
        let click = visual.update(|_, app| {
            let s = &app.global::<ThemeAdapter>().scales;
            bounds.origin
                + gpui::point(
                    crate::theme_adapter::length(200.),
                    crate::theme_adapter::length(
                        s.metric.tabstrip_height + s.space.step_1 + s.typography.code_md.line / 2.,
                    ),
                )
        });
        visual.simulate_mouse_down(click, gpui::MouseButton::Left, gpui::Modifiers::default());
        visual.simulate_mouse_up(click, gpui::MouseButton::Left, gpui::Modifiers::default());
        visual.run_until_parked();
        owner.read_with(&visual, |view, _| {
            assert!(
                view.documents.active().unwrap().selections.selections[0].head > 3000,
                "real click uses the horizontal scroll and segment origin"
            );
        });
        super::SHAPED_TEXT.with(|calls| calls.borrow_mut().clear());
        owner.update(&mut visual, |view, cx| {
            let doc = view.documents.get_mut(1).unwrap();
            doc.selections = SelectionSet::caret(900_000);
            cx.notify();
        });
        visual.run_until_parked();
        owner.read_with(&visual, |view, _| {
            let v = view.documents.active().unwrap().viewport.borrow();
            assert!(v.x > 1_000_000., "caret revealed without prefix shaping");
        });
        super::SHAPED_TEXT.with(|calls| {
            assert!(
                calls.borrow().iter().all(|len| *len <= 1024),
                "reveal must stay segmented"
            );
        });
        // Edits change the version: stale segment byte ranges must not survive.
        owner.update(&mut visual, |view, cx| {
            let doc = view.documents.get_mut(1).unwrap();
            let before = doc.selections.clone();
            doc.apply(
                &tempest_text::Transaction::new(
                    vec![tempest_text::Change::new(0..0, "x")],
                    before.clone(),
                    before,
                ),
                tempest_text::EditKind::Isolated,
                std::time::Duration::ZERO,
            )
            .unwrap();
            cx.notify();
        });
        visual.run_until_parked();
        owner.read_with(&visual, |view, _| {
            assert_eq!(
                view.documents.active().unwrap().viewport.borrow().segments[&0].len,
                1_000_001
            );
        });
    }
    #[gpui::test]
    fn hit_test_and_caret_position_agree_across_a_segment_border(cx: &mut TestAppContext) {
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
            crate::theme_adapter::register_fonts(app);
        });
        let window = cx.add_window(|window, cx| Foundation::new(window, cx));
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        visual.update(|window, app| {
            let a = app.global::<ThemeAdapter>();
            let ink = crate::theme_adapter::color(a.theme.color.text_primary);
            let text = format!("{}e\u{301}\t界👩‍💻{}", "0".repeat(1023), "0".repeat(12_000));
            let buffer = tempest_text::Buffer::new(&text);
            let cell = f32::from(super::shape("0".into(), ink, a, window).width());
            let index = super::LineSegments::new(&text, cell, 4, |g| {
                f32::from(super::shape(g.to_owned(), ink, a, window).width())
            });
            let row = super::Row {
                diagnostics: Vec::new(),
                index: 0,
                start: 0,
                len: text.len(),
                parts: index.parts[..2]
                    .iter()
                    .map(|p| super::shape_part(&buffer, 0, p, a, window))
                    .collect(),
                number: super::shape("1".into(), ink, a, window),
                inlays: Vec::new(),
            };
            let seam = index.parts[1].bytes.start;
            assert_eq!(seam, 1026, "combining cluster belongs to the first segment");
            assert!(
                (row.parts[0].x + f32::from(row.parts[0].text.width()) - row.parts[1].x).abs()
                    < 0.05,
                "measured segment origins must be continuous: shaped={} next={} cell={}",
                f32::from(row.parts[0].text.width()),
                row.parts[1].x,
                cell
            );
            for byte in [1022, 1023, 1026, 1027, 1030, 1041, 1042] {
                let x = row.x_for_byte(byte);
                assert_eq!(row.hit_test(x), byte, "byte {byte} at x={x}");
            }
            let part = &row.parts[1];
            assert_eq!(part.tabs.len(), 1);
            assert_eq!(part.hit_test(part.x), seam);
        });
    }
    #[gpui::test]
    fn editor_only_lays_out_visible_rows_and_keeps_each_tabs_viewport(cx: &mut TestAppContext) {
        let temp = tempfile::Builder::new()
            .prefix("Dự án thử ")
            .tempdir()
            .unwrap();
        let path = temp.path().join("a.ts");
        // A wide line outside the viewport must not affect the initial extent.
        let text = format!(
            "{}{}\n{}",
            "const a = 1;\n".repeat(500),
            "x".repeat(4000),
            "ếạđ\tend\n".repeat(500)
        );
        std::fs::write(&path, text).unwrap();
        let other = temp.path().join("b.ts");
        std::fs::write(&other, "other\n").unwrap();
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
        });
        let window = cx.add_window(|window, cx| {
            let mut view = Foundation::new(window, cx);
            view.open_document(path.clone(), cx);
            view
        });
        let owner = window.root(cx).unwrap();
        cx.run_until_parked();
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        let (height, first_width) = owner.read_with(&visual, |view, _| {
            let v = view.documents.active().unwrap().viewport.borrow();
            assert!(
                v.visible.end > 1 && v.visible.end < 100,
                "only viewport plus overscan"
            );
            assert!(
                v.content_width < 1000.,
                "offscreen wide line must not be scanned"
            );
            (v.height, v.content_width)
        });
        owner.update(&mut visual, |view, cx| {
            view.scroll_editor(0., 500. * 20., cx)
        });
        visual.run_until_parked();
        owner.read_with(&visual, |view, _| {
            let v = view.documents.active().unwrap().viewport.borrow();
            assert_eq!(v.visible.start, 499);
            assert!(v.content_width > first_width * 10.);
            assert_eq!(v.height, height);
        });
        owner.update(&mut visual, |view, cx| view.open_document(other, cx));
        visual.run_until_parked();
        owner.read_with(&visual, |view, _| {
            assert_eq!(view.documents.active().unwrap().viewport.borrow().y, 0.)
        });
        owner.update(&mut visual, |view, cx| {
            view.documents.switch(1);
            cx.notify();
        });
        visual.run_until_parked();
        owner.read_with(&visual, |view, _| {
            assert_eq!(view.documents.active().unwrap().viewport.borrow().y, 10000.)
        });
        visual.update(|window, app| {
            owner.update(app, |view, cx| {
                view.focus_editor(window, cx);
                let doc = view.documents.get_mut(1).unwrap();
                doc.selections = SelectionSet::caret(doc.buffer.as_ref().unwrap().line_to_byte(1));
                cx.notify();
            })
        });
        visual.run_until_parked();
        owner.read_with(&visual, |view, _| {
            assert_eq!(view.documents.active().unwrap().viewport.borrow().y, 20.)
        });
        owner.update(&mut visual, |view, cx| {
            view.documents.get_mut(1).unwrap().selections = SelectionSet {
                selections: vec![tempest_text::Selection { anchor: 0, head: 5 }],
            };
            cx.notify();
        });
        visual.run_until_parked();
        visual.update(|window, app| {
            let a = app.global::<ThemeAdapter>();
            let scale = window.scale_factor();
            let quads = window.painted_quads();
            let caret = quads
                .iter()
                .find(|q| {
                    q.background == crate::theme_adapter::color(a.theme.color.editor_caret).into()
                        && q.bounds.size.height == (a.scales.typography.code_md.line * scale).into()
                })
                .expect("painted editor caret");
            assert_eq!(
                caret.bounds.size.width,
                (a.scales.border.indicator * scale).into()
            );
            assert_eq!(
                caret.bounds.size.height,
                (a.scales.typography.code_md.line * scale).into()
            );
            let selection = quads
                .iter()
                .find(|q| {
                    q.background
                        == crate::theme_adapter::color(a.theme.color.editor_selection).into()
                })
                .expect("focused selection");
            assert_eq!(
                selection.bounds.size.height,
                (a.scales.typography.code_md.line * scale).into()
            );
            assert_eq!(
                selection.corner_radii.top_left,
                (a.scales.radius.xs * scale).into()
            );
        });
    }
}

#[cfg(test)]
mod selection_tests {
    use super::line_number_ink;
    use crate::input::tests::setup;
    use crate::{
        foundation::Foundation,
        theme_adapter::{ThemeAdapter, color},
    };
    use gpui::{Entity, TestAppContext, VisualTestContext};
    use tempest_text::Selection;
    use tempest_text::SelectionSet;

    fn selections(owner: &Entity<Foundation>, v: &mut VisualTestContext, values: Vec<Selection>) {
        owner.update(v, |view, cx| {
            let doc = view
                .documents
                .active
                .and_then(|id| view.documents.get_mut(id))
                .unwrap();
            doc.selections = SelectionSet { selections: values };
            doc.selections.normalize();
            cx.notify();
        });
        v.run_until_parked();
    }
    fn quads(
        v: &mut VisualTestContext,
        token: fn(&crate::state::theme::Colors) -> crate::state::theme::Color,
    ) -> Vec<gpui::Quad> {
        v.update(|window, app| {
            let a = app.global::<ThemeAdapter>();
            let ink = color(token(&a.theme.color));
            window
                .painted_quads()
                .into_iter()
                .filter(|q| {
                    q.background == ink.into()
                        && q.bounds.size.height
                            == (a.scales.typography.code_md.line * window.scale_factor()).into()
                })
                .collect()
        })
    }
    #[gpui::test]
    fn three_carets_paint_three_caret_quads_with_the_secondary_token(cx: &mut TestAppContext) {
        let (_t, o, mut v) = setup(cx, b"abcd\nabcd\nabcd");
        selections(
            &o,
            &mut v,
            vec![
                Selection::caret(6),
                Selection::caret(1),
                Selection::caret(11),
            ],
        );
        assert_eq!(quads(&mut v, |c| c.editor_caret).len(), 1);
        let secondary = quads(&mut v, |c| c.editor_caret_secondary);
        assert_eq!(secondary.len(), 2);
        v.update(|w, app| {
            for q in secondary {
                assert_eq!(
                    q.bounds.size.width,
                    (app.global::<ThemeAdapter>().scales.border.indicator * w.scale_factor())
                        .into()
                );
            }
        });
    }
    #[gpui::test]
    fn caret_stays_visible_across_real_stalls_before_paint(cx: &mut TestAppContext) {
        use std::time::{Duration, Instant};

        let (_t, o, mut v) = setup(cx, b"abcd\nabcd\nabcd");
        let (pause, period) = v.update(|_, app| {
            let motion = &app.global::<ThemeAdapter>().scales.motion;
            (
                Duration::from_secs_f32(motion.caret_blink_after_ms / 1000.),
                Duration::from_secs_f32(motion.caret_blink_period_ms / 1000.),
            )
        });
        o.update(&mut v, |view, cx| view.reset_caret(cx));
        let start = Instant::now();
        selections(
            &o,
            &mut v,
            vec![
                Selection::caret(6),
                Selection::caret(1),
                Selection::caret(11),
            ],
        );
        for step in 0..=4 {
            let offset = pause + period / 8 + (period / 4) * step;
            std::thread::sleep(offset.saturating_sub(start.elapsed()));
            o.update(&mut v, |_, cx| cx.notify());
            v.run_until_parked();
            let primary = quads(&mut v, |c| c.editor_caret);
            let secondary = quads(&mut v, |c| c.editor_caret_secondary);
            assert_eq!(
                (primary.len(), secondary.len()),
                (1, 2),
                "caret quads after a real stall of {:?}",
                start.elapsed()
            );
        }
    }
    #[gpui::test]
    fn secondary_selection_uses_its_own_token(cx: &mut TestAppContext) {
        let (_t, o, mut v) = setup(cx, b"abcd\nabcd");
        selections(
            &o,
            &mut v,
            vec![
                Selection { anchor: 0, head: 2 },
                Selection { anchor: 5, head: 7 },
            ],
        );
        assert_eq!(quads(&mut v, |c| c.editor_selection).len(), 1);
        assert_eq!(quads(&mut v, |c| c.editor_selection_secondary).len(), 1);
    }
    #[gpui::test]
    fn touching_selections_paint_two_quads(cx: &mut TestAppContext) {
        let (_t, o, mut v) = setup(cx, b"abcdef");
        selections(
            &o,
            &mut v,
            vec![
                Selection { anchor: 0, head: 2 },
                Selection { anchor: 2, head: 4 },
            ],
        );
        let primary = quads(&mut v, |c| c.editor_selection);
        let secondary = quads(&mut v, |c| c.editor_selection_secondary);
        assert_eq!((primary.len(), secondary.len()), (1, 1));
        assert_eq!(primary[0].bounds.right(), secondary[0].bounds.left());
        v.update(|w, app| {
            let radius = (app.global::<ThemeAdapter>().scales.radius.xs * w.scale_factor()).into();
            assert_eq!(primary[0].corner_radii.top_right, radius);
            assert_eq!(secondary[0].corner_radii.top_left, radius);
        });
    }
    #[gpui::test]
    fn unfocused_editor_paints_no_carets_and_inactive_selections(cx: &mut TestAppContext) {
        let (_t, o, mut v) = setup(cx, b"abcd\nabcd");
        selections(
            &o,
            &mut v,
            vec![
                Selection { anchor: 0, head: 2 },
                Selection { anchor: 5, head: 7 },
            ],
        );
        v.update(|window, app| {
            o.update(app, |view, cx| {
                view.focus_region(crate::state::focus::FocusRegion::Tree, window, cx)
            })
        });
        v.run_until_parked();
        assert!(quads(&mut v, |c| c.editor_caret).is_empty());
        assert!(quads(&mut v, |c| c.editor_caret_secondary).is_empty());
        assert_eq!(quads(&mut v, |c| c.editor_selection_inactive).len(), 1);
        assert_eq!(
            quads(&mut v, |c| c.editor_selection_secondary_inactive).len(),
            1
        );
    }
    #[gpui::test]
    fn current_line_highlight_follows_the_primary_only(cx: &mut TestAppContext) {
        let (_t, o, mut v) = setup(cx, b"abcd\nabcd\nabcd");
        selections(
            &o,
            &mut v,
            vec![
                Selection::caret(6),
                Selection::caret(1),
                Selection::caret(11),
            ],
        );
        let band = quads(&mut v, |c| c.editor_current_line);
        let primary = quads(&mut v, |c| c.editor_caret);
        assert_eq!(band.len(), 1);
        assert_eq!(band[0].bounds.top(), primary[0].bounds.top());
        selections(
            &o,
            &mut v,
            vec![Selection { anchor: 0, head: 7 }, Selection::caret(11)],
        );
        assert!(quads(&mut v, |c| c.editor_current_line).is_empty());
    }
    #[test]
    fn line_number_active_token_marks_the_primary_row_only() {
        for appearance in [
            crate::state::theme::Appearance::Dark,
            crate::state::theme::Appearance::Light,
        ] {
            let a = ThemeAdapter::new(appearance);
            for row in 0..3 {
                assert_eq!(
                    line_number_ink(row, 1, &a),
                    color(if row == 1 {
                        a.theme.color.editor_line_number_active
                    } else {
                        a.theme.color.editor_line_number
                    })
                );
            }
        }
    }
    #[gpui::test]
    fn primary_caret_is_painted_after_every_secondary_caret(cx: &mut TestAppContext) {
        let (_t, o, mut v) = setup(cx, b"abcd\nabcd\nabcd");
        selections(
            &o,
            &mut v,
            vec![
                Selection::caret(6),
                Selection::caret(1),
                Selection::caret(11),
            ],
        );
        let primary = quads(&mut v, |c| c.editor_caret);
        let secondary = quads(&mut v, |c| c.editor_caret_secondary);
        assert_eq!(secondary.len(), 2);
        assert!(secondary.iter().all(|q| q.order < primary[0].order));
    }
    #[gpui::test]
    fn carets_outside_the_viewport_paint_nothing(cx: &mut TestAppContext) {
        let (_t, o, mut v) = setup(cx, "abcd\n".repeat(1000).as_bytes());
        selections(
            &o,
            &mut v,
            vec![Selection::caret(1), Selection::caret(4996)],
        );
        assert_eq!(quads(&mut v, |c| c.editor_caret).len(), 1);
        assert!(quads(&mut v, |c| c.editor_caret_secondary).is_empty());
    }
    #[gpui::test]
    fn moving_a_secondary_caret_does_not_scroll_the_view(cx: &mut TestAppContext) {
        let (_t, o, mut v) = setup(cx, "abcd\n".repeat(1000).as_bytes());
        selections(&o, &mut v, vec![Selection::caret(1), Selection::caret(6)]);
        let before = o.read_with(&v, |view, _| {
            let d = view.documents.active().unwrap();
            let v = d.viewport.borrow();
            (v.x, v.y)
        });
        selections(
            &o,
            &mut v,
            vec![Selection::caret(1), Selection::caret(4996)],
        );
        o.read_with(&v, |view, _| {
            let d = view.documents.active().unwrap();
            let v = d.viewport.borrow();
            assert_eq!((v.x, v.y), before);
        });
    }
}

#[cfg(test)]
mod unnecessary_tests {
    use super::{Buffer, ThemeAdapter, color, diagnostic_code_runs};
    #[test]
    fn unnecessary_tags_fade_only_their_range_and_keep_error_severity() {
        let raw = serde_json::json!({"range":{"start":{"line":0,"character":1},"end":{"line":0,"character":3}},"severity":1,"tags":[1],"code":6133,"message":"unused"});
        let mut store = crate::state::diagnostics::Diagnostics::default();
        store.receive(
            tempest_lsp::diagnostics::Batch {
                server: tempest_lsp::lifecycle::ServerId(1),
                uri: "file:///a.ts".into(),
                version: Some(1),
                diagnostics: vec![serde_json::from_value(raw).unwrap()],
            },
            1,
            1,
            &Buffer::new("abcd"),
            tempest_lsp::lifecycle::Encoding::Utf16,
        );
        let a = ThemeAdapter::new(crate::state::theme::Appearance::Dark);
        let runs = diagnostic_code_runs(0..4, &[], &[], &store.entries, &a);
        assert_eq!(runs.len(), 3);
        assert_eq!(runs.iter().map(|r| r.len).collect::<Vec<_>>(), [1, 2, 1]);
        assert_eq!(runs[1].color, color(a.theme.color.text_muted));
        assert_ne!(runs[1].color, runs[0].color);
        assert_eq!(runs[0].color, runs[2].color);
        assert_eq!(
            store.entries[0].severity,
            crate::state::diagnostics::Severity::Error
        );
    }
}

#[cfg(test)]
mod deprecated_tests {
    use super::{
        Buffer, ThemeAdapter, code_runs, color, deprecated_code_runs, diagnostic_code_runs, length,
    };
    use crate::state::{diagnostics::Diagnostics, theme::Appearance};
    use gpui::TestAppContext;

    fn store(text: &str, start: usize, end: usize, tags: &[u32]) -> Diagnostics {
        let mut store = Diagnostics::default();
        let raw = serde_json::json!({"range":{"start":{"line":0,"character":start},"end":{"line":0,"character":end}},"severity":1,"tags":tags,"message":"deprecated"});
        store.receive(
            tempest_lsp::diagnostics::Batch {
                server: tempest_lsp::lifecycle::ServerId(1),
                uri: "file:///a.ts".into(),
                version: None,
                diagnostics: vec![serde_json::from_value(raw).unwrap()],
            },
            0,
            0,
            &Buffer::new(text),
            tempest_lsp::lifecycle::Encoding::Utf8,
        );
        store
    }

    #[gpui::test]
    fn deprecated_tag_strikes_through_only_its_range_and_keeps_its_severity_underline(
        cx: &mut TestAppContext,
    ) {
        let (_t, owner, mut v) = crate::input::tests::setup(cx, b"abcd");
        for appearance in [Appearance::Dark, Appearance::Light] {
            v.update(|_, cx| cx.set_global(ThemeAdapter::new(appearance)));
            owner.update(&mut v, |view, cx| {
                view.documents.get_mut(1).unwrap().diagnostics = store("abcd", 1, 3, &[2]);
                cx.notify();
            });
            v.run_until_parked();
            v.update(|window, cx| {
                let a = cx.global::<ThemeAdapter>();
                owner.read_with(cx, |view, cx| {
                    let entries = &view.documents.active().unwrap().diagnostics.entries;
                    let runs = deprecated_code_runs(
                        "abcd",
                        0..4,
                        &[],
                        entries,
                        diagnostic_code_runs(0..4, &[], &[], entries, a),
                        a,
                    );
                    assert_eq!(
                        runs.iter()
                            .map(|r| (r.len, r.strikethrough.is_some()))
                            .collect::<Vec<_>>(),
                        [(1, false), (2, true), (1, false)]
                    );
                    assert_eq!(runs[1].strikethrough.unwrap().color, Some(runs[1].color));
                    assert_eq!(
                        runs[1].strikethrough.unwrap().thickness,
                        length(a.scales.metric.squiggle_thickness)
                    );
                    assert!(window.painted_underlines().iter().any(|u| u.color
                        == color(a.theme.color.diag_error)
                        && u.wavy == true.into()));
                    let area = view.input.bounds.unwrap().1;
                    let glyph = view.input_range_bounds(1..3, area, window, cx).unwrap();
                    let expected = window.pixel_snap_bounds(glyph).scale(window.scale_factor());
                    let strikes: Vec<_> = window
                        .painted_underlines()
                        .into_iter()
                        .filter(|u| {
                            u.color == runs[1].color
                                && u.wavy == false.into()
                                && u.bounds.origin.x == expected.origin.x
                                && u.bounds.size.width == expected.size.width
                        })
                        .collect();
                    assert_eq!(
                        strikes.len(),
                        1,
                        "the deprecated glyphs must actually paint their line-through"
                    );
                    assert!(strikes[0].bounds.origin.y > expected.origin.y);
                    assert!(strikes[0].bounds.bottom() < expected.bottom());
                });
            });
        }
    }
    #[test]
    fn a_strikethrough_edge_never_splits_a_grapheme() {
        let text = "a👩‍💻e\u{301}z";
        let a = ThemeAdapter::new(Appearance::Dark);
        for (start, end, expected) in [(5, 8, 1..12), (13, 15, 12..15)] {
            let store = store(text, start, end, &[1, 2]);
            let runs = deprecated_code_runs(
                text,
                0..text.len(),
                &[],
                &store.entries,
                code_runs(0..text.len(), &[], &[], &a),
                &a,
            );
            let mut offset = 0;
            let mut struck = Vec::new();
            for run in runs {
                if run.strikethrough.is_some() {
                    struck.push(offset..offset + run.len);
                }
                offset += run.len;
            }
            assert_eq!(struck, [expected]);
        }
    }
}

#[cfg(test)]
mod find_walk_tests {
    use super::FIND_BOUNDS_CALLS;
    use crate::{
        input::tests::setup,
        theme_adapter::{ThemeAdapter, color},
    };
    use gpui::TestAppContext;
    use tempest_text::{Selection, SelectionSet};

    #[gpui::test]
    fn find_paint_visits_only_intersecting_rows_and_ranges(cx: &mut TestAppContext) {
        let (_t, owner, mut visual) = setup(cx, "aa\n".repeat(200).as_bytes());
        visual.simulate_keystrokes("cmd-f");
        for scoped in [false, true] {
            if scoped {
                owner.update(&mut visual, |view, cx| {
                    view.documents.get_mut(1).unwrap().selections = SelectionSet {
                        selections: (0..200)
                            .map(|row| Selection {
                                anchor: row * 3,
                                head: row * 3 + 2,
                            })
                            .collect(),
                    };
                    cx.notify();
                });
                visual.simulate_keystrokes("alt-cmd-l");
            }
            visual.run_until_parked();
            owner.read_with(&visual, |view, _| {
                let marks = &view.documents.active().unwrap().find;
                assert_eq!(marks.ranges.len(), 200);
                assert_eq!(marks.scope.len(), if scoped { 200 } else { 0 });
            });
            visual.update(|window, app| {
                FIND_BOUNDS_CALLS.with(|calls| calls.set(0));
                window.refresh();
                window.draw(app).clear(app);
                let visits = FIND_BOUNDS_CALLS.with(|calls| calls.get());
                let rows = owner
                    .read(app)
                    .documents
                    .active()
                    .unwrap()
                    .viewport
                    .borrow()
                    .visible
                    .len();
                assert!(rows > 1 && rows < 200);
                let layers = if scoped { 2 } else { 1 };
                assert!(
                    visits >= rows && visits <= rows * layers + 1,
                    "{visits} range/row bounds lookups for {rows} rows (scoped={scoped})"
                );
                let colors = &app.global::<ThemeAdapter>().theme.color;
                let quads = window.painted_quads();
                for ink in [colors.editor_find_match, colors.editor_find_match_current] {
                    assert!(
                        quads
                            .iter()
                            .any(|quad| quad.background == color(ink).into())
                    );
                }
                if scoped {
                    assert!(
                        quads
                            .iter()
                            .any(|quad| quad.background == color(colors.editor_find_scope).into())
                    );
                }
            });
        }
    }
}

#[cfg(test)]
pub(crate) mod display_tests {
    use super::{DisplayRow, FIND_BOUNDS_CALLS, FIND_RANGE_VISITS, SHAPED_TEXT, USAGE_ROW_LOOKUPS};
    use crate::{
        foundation::Foundation,
        input::tests::setup,
        state::{
            diagnostics::{
                DIAGNOSTIC_ENTRY_VISITS, DIAGNOSTIC_ROW_INTERSECTIONS, Diagnostic, Severity,
            },
            documents::Document,
            find::Key,
            folds::Fold,
            occurrences::{OCCURRENCE_SEARCH_BYTES, Session},
            snippet::{RANGE_MAP_VISITS, SnippetSession},
            usages::MARK_VISITS,
        },
        theme_adapter::{ThemeAdapter, color},
    };
    use gpui::{Entity, TestAppContext, VisualTestContext};
    use std::{cell::RefCell, ops::Range, sync::Arc};
    use tempest_lsp::{highlight::Kind, lifecycle::ServerId};
    use tempest_text::{Selection, SelectionSet};

    #[derive(Default)]
    struct LaidOut {
        rows: Vec<(usize, usize, String)>,
        gutter: f32,
    }

    thread_local! {
        static LAID_OUT: RefCell<Option<LaidOut>> = const { RefCell::new(None) };
    }

    pub(super) fn observe_layout(rows: &[DisplayRow], gutter: f32) {
        LAID_OUT.with(|layout| {
            if let Some(layout) = layout.borrow_mut().as_mut() {
                layout.rows = rows
                    .iter()
                    .map(|row| (row.index, row.display, row.number.text.to_string()))
                    .collect();
                layout.gutter = gutter;
            }
        });
    }

    #[derive(Debug, PartialEq, Eq)]
    struct PaintWork {
        laid_out: usize,
        shaped: usize,
        diagnostics: usize,
        intersections: usize,
        find_bounds: usize,
        find_ranges: usize,
        usage_rows: usize,
        usage_marks: usize,
        snippet_ranges: usize,
        occurrence_bytes: usize,
    }

    fn draw(visual: &mut VisualTestContext) -> (LaidOut, PaintWork) {
        let counters = [
            &DIAGNOSTIC_ENTRY_VISITS,
            &DIAGNOSTIC_ROW_INTERSECTIONS,
            &FIND_BOUNDS_CALLS,
            &FIND_RANGE_VISITS,
            &USAGE_ROW_LOOKUPS,
            &MARK_VISITS,
            &RANGE_MAP_VISITS,
            &OCCURRENCE_SEARCH_BYTES,
        ];
        for counter in counters {
            counter.with(|count| count.set(0));
        }
        SHAPED_TEXT.with(|calls| calls.borrow_mut().clear());
        LAID_OUT.with(|layout| layout.replace(Some(LaidOut::default())));
        visual.update(|window, app| {
            window.refresh();
            window.draw(app).clear(app);
        });
        let layout = LAID_OUT.with(|layout| layout.take().unwrap());
        let get = |counter: &'static std::thread::LocalKey<std::cell::Cell<usize>>| {
            counter.with(|count| count.get())
        };
        let work = PaintWork {
            laid_out: layout.rows.len(),
            shaped: SHAPED_TEXT.with(|calls| calls.borrow().len()),
            diagnostics: get(&DIAGNOSTIC_ENTRY_VISITS),
            intersections: get(&DIAGNOSTIC_ROW_INTERSECTIONS),
            find_bounds: get(&FIND_BOUNDS_CALLS),
            find_ranges: get(&FIND_RANGE_VISITS),
            usage_rows: get(&USAGE_ROW_LOOKUPS),
            usage_marks: get(&MARK_VISITS),
            snippet_ranges: get(&RANGE_MAP_VISITS),
            occurrence_bytes: get(&OCCURRENCE_SEARCH_BYTES),
        };
        (layout, work)
    }

    pub(super) fn fold(doc: &mut Document, header: usize, last: usize) {
        let buffer = doc.buffer.as_ref().unwrap();
        assert!(last + 1 < buffer.line_count());
        assert!(doc.folds.insert(
            buffer,
            Fold {
                start: buffer.line_to_byte(header + 1) - 1,
                end: buffer.line_to_byte(last + 1) - 1,
                closer: None,
            },
        ));
    }

    fn block(owner: &Entity<Foundation>, visual: &mut VisualTestContext, hidden: usize) {
        owner.update(visual, |view, cx| {
            fold(view.documents.get_mut(1).unwrap(), 0, hidden);
            cx.notify();
        });
    }

    #[gpui::test]
    fn folded_rows_are_not_laid_out_and_rows_below_move_up(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, b"header\nbody\nbody\nbelow\nlast");
        block(&owner, &mut visual, 2);
        let (layout, _) = draw(&mut visual);
        assert_eq!(
            layout
                .rows
                .iter()
                .map(|row| (row.0, row.1))
                .collect::<Vec<_>>(),
            [(0, 0), (3, 1), (4, 2)]
        );
    }

    #[gpui::test]
    fn gutter_numbers_skip_hidden_rows(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, b"a\nb\nc\nd\ne\nf");
        owner.update(&mut visual, |view, cx| {
            let doc = view.documents.get_mut(1).unwrap();
            fold(doc, 0, 1);
            fold(doc, 2, 4);
            cx.notify();
        });
        let (layout, _) = draw(&mut visual);
        assert_eq!(
            layout
                .rows
                .iter()
                .map(|row| row.2.as_str())
                .collect::<Vec<_>>(),
            ["1", "3", "6"]
        );
    }

    #[gpui::test]
    fn gutter_width_counts_physical_rows(cx: &mut TestAppContext) {
        let text = format!("header\n{}below", "body\n".repeat(1_000));
        let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
        let (unfolded, _) = draw(&mut visual);
        block(&owner, &mut visual, 1_000);
        let (folded, _) = draw(&mut visual);
        assert_eq!(folded.rows.len(), 2);
        assert_eq!(folded.gutter, unfolded.gutter);
    }

    #[gpui::test]
    fn content_height_counts_display_rows(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, b"head\none\ntwo\nthree\nbelow");
        block(&owner, &mut visual, 3);
        draw(&mut visual);
        owner.read_with(&visual, |view, cx| {
            let doc = view.documents.active().unwrap();
            let line = cx.global::<ThemeAdapter>().scales.typography.code_md.line;
            let viewport = doc.viewport.borrow();
            assert_eq!(viewport.content_height, 2. * line);
            assert_eq!(viewport.visible, 0..2);
        });
    }

    #[gpui::test]
    fn selection_across_a_fold_paints_only_visible_rows(cx: &mut TestAppContext) {
        let text = "abc\nhidden\nhidden\nhidden\nbelow";
        let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
        block(&owner, &mut visual, 3);
        owner.update(&mut visual, |view, cx| {
            view.documents.get_mut(1).unwrap().selections = SelectionSet {
                selections: vec![Selection {
                    anchor: 1,
                    head: text.len(),
                }],
            };
            cx.notify();
        });
        draw(&mut visual);
        visual.update(|window, cx| {
            let a = cx.global::<ThemeAdapter>();
            let scale = window.scale_factor();
            let (_, area) = owner.read(cx).input.bounds.unwrap();
            let y = f32::from(area.origin.y) + a.scales.space.step_1;
            let mut origins = window
                .painted_quads()
                .iter()
                .filter(|quad| quad.background == color(a.theme.color.editor_selection).into())
                .map(|quad| quad.bounds.origin.y.as_f32())
                .collect::<Vec<_>>();
            origins.sort_by(f32::total_cmp);
            assert_eq!(
                origins,
                [y * scale, (y + a.scales.typography.code_md.line) * scale]
            );
        });
    }

    fn diagnostic(range: Range<usize>) -> Diagnostic {
        Diagnostic {
            server: ServerId(1),
            range,
            severity: Severity::Error,
            deprecated: false,
            unnecessary: false,
            source: None,
            code: None,
            message: "example diagnostic".into(),
        }
    }

    fn prime_find(view: &mut Foundation) {
        let active = view.documents.active.unwrap();
        let bar = view.find.get_or_insert_with(Default::default);
        bar.active_document = Some(active);
        let doc = view.documents.get_mut(active).unwrap();
        doc.find.key = Some(Key {
            document: active,
            version: doc.version,
            query: bar.query.text(),
            options: bar.options,
            scope: doc.find.scope.clone(),
        });
    }

    fn set_marks(view: &mut Foundation, hidden: usize, indexed: bool) {
        prime_find(view);
        let doc = view.documents.get_mut(1).unwrap();
        fold(doc, 0, hidden);
        let buffer = doc.buffer.as_ref().unwrap();
        let last = buffer.line_to_byte(hidden + 1);
        let content_end = buffer.len_bytes();
        let mut matches = vec![0..3];
        if indexed {
            matches.extend((1..=hidden).map(|row| {
                let start = buffer.line_to_byte(row);
                start..start + 3
            }));
        }
        matches.push(last..last + 3);
        doc.find.ranges = Arc::new(matches.clone());
        doc.usages.replace(
            matches
                .iter()
                .cloned()
                .map(|range| (range, Kind::Read))
                .collect(),
        );
        doc.usages.version = doc.version;
        let mut session = Session::start(buffer, &mut doc.selections).unwrap();
        session.highlight = true;
        view.occurrences = Some((doc.id, doc.version, doc.selections.clone(), session));
        doc.snippet = SnippetSession::start(
            vec![
                vec![0..3],
                matches[1..].to_vec(),
                vec![content_end..content_end],
            ],
            &doc.selections,
        );
        doc.diagnostics.entries = Arc::new(vec![
            diagnostic(0..content_end),
            diagnostic(buffer.line_to_byte(1)..buffer.line_to_byte(1) + 3),
        ]);
    }

    pub(crate) struct EditorOnly(pub(crate) Entity<Foundation>);

    impl gpui::Render for EditorOnly {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            cx: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            self.0.update(cx, |view, cx| view.editor(true, cx).unwrap())
        }
    }

    fn marked_frame(cx: &mut TestAppContext, hidden: usize, dense: bool) -> PaintWork {
        let body = if dense { "hit\n" } else { "zzz\n" };
        let text = format!("hit\n{}hit", body.repeat(hidden));
        let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
        owner.update(&mut visual, |view, _| set_marks(view, hidden, dense));
        // The shell clears language usages while the occurrence session is
        // active. Feed the document's mark snapshots to the production editor.
        visual.update(|window, app| window.replace_root(app, |_, _| EditorOnly(owner.clone())));
        draw(&mut visual).1
    }

    #[gpui::test]
    fn hidden_marks_cost_nothing_at_acquisition(cx: &mut TestAppContext) {
        let sparse = marked_frame(cx, 10_000, false);
        let dense = marked_frame(cx, 10_000, true);
        assert_eq!(dense, sparse);
        assert_eq!(dense.find_ranges, 2);
        assert!(dense.find_bounds >= 2 && dense.usage_rows >= 2);
        assert_eq!(dense.usage_marks, 2);
        assert_eq!(dense.snippet_ranges, 2);
        assert_eq!(dense.occurrence_bytes, 7);
    }

    #[gpui::test]
    fn frame_work_is_independent_of_hidden_row_count(cx: &mut TestAppContext) {
        let short = marked_frame(cx, 1_000, true);
        let long = marked_frame(cx, 50_000, true);
        assert_eq!(long, short);
        assert_eq!(long.laid_out, 2);
        assert!(long.shaped >= 4);
        assert_eq!(long.diagnostics, 2);
        assert_eq!(long.intersections, 2);
    }

    #[gpui::test]
    fn occurrences_search_only_visible_runs(cx: &mut TestAppContext) {
        let text = format!("hit\n{}hit", "hit\n".repeat(1_000));
        let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
        owner.update(&mut visual, |view, cx| {
            set_marks(view, 1_000, false);
            cx.notify();
        });
        let (_, work) = draw(&mut visual);
        assert_eq!(work.occurrence_bytes, "hit\nhit".len());
        visual.update(|window, cx| {
            let ink = color(cx.global::<ThemeAdapter>().theme.color.editor_occurrence);
            assert_eq!(
                window
                    .painted_quads()
                    .iter()
                    .filter(|q| q.background == ink.into())
                    .count(),
                1
            );
        });
    }

    #[gpui::test]
    fn snippet_paint_asks_only_visible_runs(cx: &mut TestAppContext) {
        let text = format!("hit\n{}hit", "zzz\n".repeat(1_000));
        let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
        owner.update(&mut visual, |view, cx| {
            set_marks(view, 1_000, true);
            let doc = view.documents.get_mut(1).unwrap();
            let selections = &doc.selections;
            let end = text.len();
            let start = end - 3;
            doc.snippet = SnippetSession::start(
                vec![vec![0..3], vec![0..end, start..start], vec![end..end]],
                selections,
            );
            cx.notify();
        });
        let (_, work) = draw(&mut visual);
        assert_eq!(
            work.snippet_ranges, 4,
            "two visible rows of the spanning stop and a zero-width stop"
        );
        visual.update(|window, cx| {
            let ink = color(
                cx.global::<ThemeAdapter>()
                    .theme
                    .color
                    .editor_snippet_placeholder,
            );
            assert_eq!(
                window
                    .painted_quads()
                    .iter()
                    .filter(|q| q.background == ink.into())
                    .count(),
                4
            );
        });
    }

    #[gpui::test]
    fn diagnostics_visit_entries_once_and_intersect_visible_rows_only(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, b"a\nb\nc\nd\ne\nf");
        owner.update(&mut visual, |view, cx| {
            let doc = view.documents.get_mut(1).unwrap();
            fold(doc, 0, 1);
            fold(doc, 2, 4);
            doc.diagnostics.entries = Arc::new(vec![
                diagnostic(0..11),
                diagnostic(2..3),
                diagnostic(10..10),
            ]);
            cx.notify();
        });
        let (_, work) = draw(&mut visual);
        assert_eq!((work.diagnostics, work.intersections), (3, 4));
    }

    #[gpui::test]
    fn diagnostic_hit_targets_below_a_fold_use_the_display_row(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, b"a\nb\nc\nd\nerror");
        block(&owner, &mut visual, 3);
        owner.update(&mut visual, |view, cx| {
            view.documents.get_mut(1).unwrap().diagnostics.entries =
                Arc::new(vec![diagnostic(8..13)]);
            cx.notify();
        });
        draw(&mut visual);
        owner.read_with(&visual, |view, cx| {
            let scales = &cx.global::<ThemeAdapter>().scales;
            let (_, area) = view.input.bounds.unwrap();
            assert_eq!(view.diagnostic_targets.len(), 1);
            assert_eq!(
                view.diagnostic_targets[0].bounds.y,
                f32::from(area.origin.y) + scales.space.step_1 + scales.typography.code_md.line
            );
        });
    }

    #[gpui::test]
    fn squiggle_on_a_header_stops_at_the_row_end(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, b"abc\nlong hidden row\nbelow");
        block(&owner, &mut visual, 1);
        owner.update(&mut visual, |view, cx| {
            view.documents.get_mut(1).unwrap().diagnostics.entries =
                Arc::new(vec![diagnostic(0..19)]);
            cx.notify();
        });
        draw(&mut visual);
        visual.update(|window, cx| {
            let view = owner.read(cx);
            let (_, area) = view.input.bounds.unwrap();
            let glyphs = view.input_range_bounds(0..3, area, window, cx).unwrap();
            let target = &view.diagnostic_targets[0].bounds;
            assert_eq!(view.diagnostic_targets.len(), 1);
            assert_eq!(target.x + target.width, glyphs.right().as_f32());
            let ink = color(cx.global::<ThemeAdapter>().theme.color.diag_error);
            let squiggles = window
                .painted_underlines()
                .into_iter()
                .filter(|u| u.color == ink && u.wavy == true.into())
                .collect::<Vec<_>>();
            assert_eq!(squiggles.len(), 1);
            let expected = window
                .pixel_snap_bounds(glyphs)
                .scale(window.scale_factor());
            assert_eq!(squiggles[0].bounds.right(), expected.right());
        });
    }
    mod input_routing {
        use super::{block, draw, fold, prime_find, setup};
        use crate::{
            foundation::Foundation,
            input::tests::state,
            measurement::{HoverArrangement, HoverProbe},
            theme_adapter::{ThemeAdapter, color, length},
        };
        use gpui::{
            App, Entity, EntityInputHandler, Modifiers, MouseButton, Pixels, Point, TestAppContext,
            VisualTestContext, point,
        };
        use std::{ops::Range, sync::Arc};
        use tempest_text::Selection;

        const TEXT: &str = "header\nbody\nbody\n}\nbelow";

        fn row_top(view: &Foundation, display: usize, cx: &App) -> Pixels {
            let area = view.input.bounds.unwrap().1;
            let s = &cx.global::<ThemeAdapter>().scales;
            let doc = view.documents.active().unwrap();
            area.origin.y
                + length(
                    s.space.step_1 + display as f32 * s.typography.code_md.line
                        - doc.viewport.borrow().y,
                )
        }

        fn pointer(
            owner: &Entity<Foundation>,
            visual: &mut VisualTestContext,
            display: usize,
            column: f32,
        ) -> Point<Pixels> {
            visual.update(|window, cx| {
                let view = owner.read(cx);
                let area = view.input.bounds.unwrap().1;
                let a = cx.global::<ThemeAdapter>();
                let text_start = view
                    .input_range_bounds(0..0, area, window, cx)
                    .unwrap()
                    .origin
                    .x;
                let cell =
                    super::super::shape("0".into(), color(a.theme.color.text_primary), a, window)
                        .width();
                point(
                    text_start + cell * column,
                    row_top(view, display, cx) + length(a.scales.typography.code_md.line / 2.),
                )
            })
        }

        #[gpui::test]
        fn click_below_a_fold_hits_the_row_on_screen(cx: &mut TestAppContext) {
            let (_temp, owner, mut visual) = setup(cx, TEXT.as_bytes());
            block(&owner, &mut visual, 3);
            draw(&mut visual);
            let at = pointer(&owner, &mut visual, 1, 2.);
            visual.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
            visual.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
            assert_eq!(
                state(&owner, &visual).1,
                Selection::caret(TEXT.find("below").unwrap() + 2)
            );
        }

        #[gpui::test]
        fn drag_across_a_fold_extends_to_the_row_on_screen(cx: &mut TestAppContext) {
            let (_temp, owner, mut visual) = setup(cx, TEXT.as_bytes());
            block(&owner, &mut visual, 3);
            draw(&mut visual);
            let start = pointer(&owner, &mut visual, 0, 1.);
            let end = pointer(&owner, &mut visual, 1, 2.);
            visual.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
            visual.simulate_mouse_move(end, MouseButton::Left, Modifiers::default());
            visual.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
            assert_eq!(
                state(&owner, &visual).1,
                Selection {
                    anchor: 1,
                    head: TEXT.find("below").unwrap() + 2
                },
            );
        }

        #[gpui::test]
        fn ime_bounds_use_the_display_row(cx: &mut TestAppContext) {
            let (_temp, owner, mut visual) = setup(cx, TEXT.as_bytes());
            block(&owner, &mut visual, 3);
            draw(&mut visual);
            let byte = TEXT.find("below").unwrap();
            visual.update(|window, app| {
                owner.update(app, |view, cx| {
                    let area = view.input.bounds.unwrap().1;
                    let bounds = view
                        .bounds_for_range(byte..byte + 2, area, window, cx)
                        .unwrap();
                    assert_eq!(bounds.origin.y, row_top(view, 1, cx));
                    assert!(
                        bounds.size.width
                            > length(cx.global::<ThemeAdapter>().scales.border.hairline)
                    );
                })
            });
        }

        #[gpui::test]
        fn ime_index_on_a_placeholder_is_the_header_end(cx: &mut TestAppContext) {
            let text = "H\n😀\nbody\nnext\nbody\nbelow";
            let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
            owner.update(&mut visual, |view, cx| {
                let doc = view.documents.get_mut(1).unwrap();
                fold(doc, 0, 2);
                fold(doc, 3, 4);
                cx.notify();
            });
            draw(&mut visual);
            let mut at = pointer(&owner, &mut visual, 1, 4.);
            visual.update(|window, app| {
                owner.update(app, |view, cx| {
                    let metric = &cx.global::<ThemeAdapter>().scales.metric;
                    at.x += length(metric.fold_placeholder_gap + metric.fold_placeholder_pad_x);
                    let prefix_end = text.find("next").unwrap() + "next".len();
                    assert_eq!(
                        view.character_index_for_point(at, window, cx),
                        Some(text[..prefix_end].encode_utf16().count()),
                    );
                })
            });
        }

        #[gpui::test]
        fn caret_anchor_rect_below_a_fold_matches_the_painted_caret(cx: &mut TestAppContext) {
            let (_temp, owner, mut visual) = setup(cx, TEXT.as_bytes());
            block(&owner, &mut visual, 3);
            let byte = TEXT.find("below").unwrap() + 1;
            owner.update(&mut visual, |view, cx| {
                view.select_at(byte, false, false, cx)
            });
            draw(&mut visual);
            visual.update(|window, cx| {
                let view = owner.read(cx);
                let (anchor, _) = view.caret_anchor_rect(byte, window, cx).unwrap();
                let a = cx.global::<ThemeAdapter>();
                let y = f32::from(row_top(view, 1, cx));
                assert_eq!(anchor.y, y);
                let ink = color(a.theme.color.editor_caret);
                let scale = window.scale_factor();
                let quads = window.painted_quads();
                let caret = quads
                    .iter()
                    .find(|quad| {
                        quad.background == ink.into()
                            && quad.bounds.size.height
                                == (a.scales.typography.code_md.line * scale).into()
                            && quad.bounds.size.width == (a.scales.border.indicator * scale).into()
                    })
                    .expect("painted editor caret");
                assert_eq!(caret.bounds.origin.y.as_f32(), anchor.y * scale);
                assert!((caret.bounds.origin.x.as_f32() - anchor.x * scale).abs() <= 0.5);
            });
        }

        fn prove_platform_input(
            owner: &Entity<Foundation>,
            visual: &mut VisualTestContext,
            original: &str,
            at: usize,
        ) {
            owner.update(visual, |view, cx| view.select_at(at, false, false, cx));
            visual.run_until_parked();
            visual.simulate_input("x");
            assert_eq!(
                state(owner, visual).0,
                format!("{}x{}", &original[..at], &original[at..]),
            );
            visual.simulate_keystrokes("cmd-z");
            assert_eq!(state(owner, visual).0, original);
        }

        fn mark(owner: &Entity<Foundation>, visual: &mut VisualTestContext, marked: &str) {
            visual.update(|window, app| {
                owner.update(app, |view, cx| {
                    view.replace_and_mark_text_in_range(None, marked, None, window, cx);
                })
            });
        }

        #[gpui::test]
        fn composition_preview_maps_folds_without_mutating_them(cx: &mut TestAppContext) {
            let text = "prefix\nheader\nbody\nbelow";
            let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
            owner.update(&mut visual, |view, cx| {
                fold(view.documents.get_mut(1).unwrap(), 1, 2);
                cx.notify();
            });
            prove_platform_input(&owner, &mut visual, text, 0);
            let committed = owner.read_with(&visual, |view, _| {
                view.documents
                    .active()
                    .unwrap()
                    .folds
                    .header(1)
                    .unwrap()
                    .clone()
            });
            mark(&owner, &mut visual, "\n");
            let (layout, _) = draw(&mut visual);
            assert_eq!(
                layout.rows.iter().map(|r| r.0).collect::<Vec<_>>(),
                [0, 1, 2, 4]
            );
            owner.read_with(&visual, |view, _| {
                let doc = view.documents.active().unwrap();
                assert_eq!(doc.folds.header(1), Some(&committed));
                assert_eq!(doc.folds.map().to_buffer(2), 3);
            });
            assert_eq!(state(&owner, &visual).0, text);
            visual.run_until_parked();
            visual.simulate_keystrokes("cmd-z");
            let (layout, _) = draw(&mut visual);
            assert_eq!(
                layout.rows.iter().map(|r| r.0).collect::<Vec<_>>(),
                [0, 1, 3]
            );
        }

        #[gpui::test]
        fn preview_newline_above_the_current_match_keeps_the_match_row(cx: &mut TestAppContext) {
            let text = "prefix\nheader\nbody\nmatch";
            let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
            owner.update(&mut visual, |view, cx| {
                fold(view.documents.get_mut(1).unwrap(), 1, 2);
                cx.notify();
            });
            prove_platform_input(&owner, &mut visual, text, 0);
            mark(&owner, &mut visual, "\n");
            owner.update(&mut visual, |view, cx| {
                prime_find(view);
                view.find.as_ref().unwrap().reveal_current.set(true);
                let doc = view.documents.get_mut(1).unwrap();
                let start = text.find("match").unwrap();
                let range = start..start + "m".len();
                doc.find.ranges = Arc::new(vec![range.clone()]);
                doc.find.current = Some(range);
                cx.notify();
            });
            draw(&mut visual);
            visual.update(|window, cx| {
                let ink = color(
                    cx.global::<ThemeAdapter>()
                        .theme
                        .color
                        .editor_find_match_current,
                );
                let quads = window.painted_quads();
                let quad = quads
                    .iter()
                    .find(|quad| quad.background == ink.into())
                    .unwrap();
                let expected = row_top(owner.read(cx), 3, cx) * window.scale_factor();
                assert_eq!(quad.bounds.origin.y.as_f32(), f32::from(expected));
            });
        }

        #[gpui::test]
        fn hover_probe_walks_display_rows(cx: &mut TestAppContext) {
            let (_temp, owner, mut visual) = setup(cx, b"h\nhidden\nabc");
            block(&owner, &mut visual, 1);
            draw(&mut visual);
            visual.update(|window, app| {
                owner.update(app, |view, cx| {
                    let HoverArrangement::Pointer(at) =
                        view.arrange_language_hover(HoverProbe::Pointer(1), window, cx)
                    else {
                        panic!("expected first character below the fold");
                    };
                    let line = cx.global::<ThemeAdapter>().scales.typography.code_md.line;
                    assert_eq!(at.y, row_top(view, 1, cx) + length(line / 2.));
                })
            });
        }

        #[gpui::test]
        fn telex_composition_on_a_row_below_a_fold_places_marked_text_and_bounds_on_that_row(
            cx: &mut TestAppContext,
        ) {
            let (_temp, owner, mut visual) = setup(cx, TEXT.as_bytes());
            block(&owner, &mut visual, 3);
            let byte = TEXT.find("below").unwrap();
            prove_platform_input(&owner, &mut visual, TEXT, byte);
            mark(&owner, &mut visual, "tiế");
            draw(&mut visual);
            visual.update(|window, app| {
                owner.update(app, |view, cx| {
                    let range = byte..byte + "tiế".encode_utf16().count();
                    assert_eq!(view.marked_text_range(window, cx), Some(range.clone()));
                    let mut adjusted: Option<Range<usize>> = None;
                    assert_eq!(
                        view.text_for_range(range.clone(), &mut adjusted, window, cx)
                            .as_deref(),
                        Some("tiế")
                    );
                    let area = view.input.bounds.unwrap().1;
                    let rect = view.bounds_for_range(range, area, window, cx).unwrap();
                    assert_eq!(rect.origin.y, row_top(view, 1, cx));
                    let a = cx.global::<ThemeAdapter>();
                    let scale = window.scale_factor();
                    let underline_y = (rect.bottom() - length(a.scales.border.hairline)) * scale;
                    assert!(window.painted_quads().iter().any(|quad| {
                        quad.background == color(a.theme.color.text_primary).into()
                            && quad.bounds.origin.y.as_f32() == f32::from(underline_y)
                    }));
                })
            });
            assert_eq!(state(&owner, &visual).0, TEXT);
            visual.simulate_keystrokes("t->tiếng");
            assert_eq!(
                state(&owner, &visual).0,
                format!("{}tiếng{}", &TEXT[..byte], &TEXT[byte..])
            );
        }
    }
}

impl Foundation {
    fn open_color_picker_at(
        &mut self,
        byte: usize,
        x: f32,
        row: &DisplayRow,
        row_top: Pixels,
        event: &MouseDownEvent,
        editor: Bounds<Pixels>,
        painted_buffer: &Buffer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if event.button != MouseButton::Left
            || event.modifiers != Modifiers::default()
            || row.inlays.is_empty()
        {
            return false;
        }
        let Some((range, anchor)) = (|| {
            let doc = self.documents.active()?;
            let map = self.visible_display_map(None)?;
            let local = point(length(x), event.position.y - row_top);
            let (literal, square) = inlays::swatch_at(
                &doc.viewport.borrow(),
                painted_buffer,
                row.index,
                local,
                &map,
                cx.global::<ThemeAdapter>(),
                window,
                self.view_mode.mode(),
            )?;
            let range = byte..byte + literal.range.len();
            let painted = painted_buffer.slice(literal.range).ok()?;
            let current = doc.buffer.as_ref()?.slice(range.clone()).ok()?;
            if !painted
                .chunks()
                .flat_map(str::bytes)
                .eq(current.chunks().flat_map(str::bytes))
            {
                return None;
            }
            Some((
                range,
                Bounds::new(event.position - local + square.origin, square.size),
            ))
        })() else {
            return false;
        };
        self.open_color_picker(range, anchor, editor, window, cx)
    }
}

#[cfg(test)]
#[path = "lens_gutter_tests.rs"]
mod lens_gutter_tests;

pub(crate) fn code_vision_cell(a: &ThemeAdapter, window: &Window) -> f32 {
    shape("0".into(), color(a.theme.color.text_primary), a, window)
        .width()
        .into()
}

impl EditorElement {
    #[allow(clippy::too_many_arguments)]
    fn layout_code_vision(
        &self,
        rows: &[(usize, usize)],
        bounds: Bounds<Pixels>,
        gutter: f32,
        top: f32,
        sticky: usize,
        line_height: f32,
        window: &mut Window,
        cx: &mut App,
    ) -> crate::code_vision::Frame {
        if !self.owner.read(cx).code_vision.tracks(self.document) {
            return crate::code_vision::Frame::default();
        }
        let v = self.viewport.borrow();
        let visible = v.visible.clone();
        let paint = crate::code_vision::Paint {
            document: self.document,
            group: self.pane,
            version: self.version.0,
            buffer: &self.buffer,
            preview: self.usages.preview.as_ref(),
            rows,
            content: Bounds::from_corners(
                bounds.origin + point(length(gutter), length(top)),
                bounds.bottom_right(),
            ),
            sticky_height: length(sticky as f32 * line_height),
            scroll_x: v.x,
            scroll_y: v.y,
            line_height,
            tab_width: self.tab_width,
        };
        drop(v);
        let lines = paint.visible_lines();
        self.owner.update(cx, |this, cx| {
            this.code_vision_viewport(self.document, self.pane, visible, lines, cx);
        });
        if rows.is_empty() {
            return crate::code_vision::Frame::default();
        }
        paint.layout(&self.owner, cx.global::<ThemeAdapter>(), window, cx)
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_code_vision(
        &self,
        layout: &Layout,
        bounds: Bounds<Pixels>,
        text_left: Pixels,
        scroll_x: f32,
        scroll_y: f32,
        a: &ThemeAdapter,
        window: &mut Window,
        cx: &mut App,
    ) {
        layout.code_vision.draw(
            Bounds::from_corners(
                point(text_left, bounds.origin.y + length(layout.top)),
                bounds.bottom_right(),
            ),
            point(length(scroll_x), length(scroll_y)),
            a.scales.typography.code_md.line,
            window,
            cx,
        );
        let host = &self.owner.read(cx).code_vision;
        if self.primary && host.perf_document == Some(self.document) {
            let at = crate::measurement::now();
            crate::measurement::record(|m| {
                m.code_vision.as_mut().unwrap().painted(
                    scroll_y,
                    layout.code_vision.hits.len(),
                    at,
                );
            });
        }
        #[cfg(test)]
        crate::code_vision_tests::observe_hits(&layout.code_vision.hits);
        if self.primary && host.scene_query.is_some() {
            self.owner.update(cx, |this, _| {
                this.observe_code_vision_scene(&layout.code_vision.hits)
            });
        }
    }
}

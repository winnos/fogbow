//! Per-document, per-server byte decorations and diagnostic hover decisions.
use super::{
    documents::DocumentId,
    theme::{Color, Colors},
    tooltip::Rect,
};
use std::{ops::Range, sync::Arc};
use tempest_lsp::{
    diagnostics::Batch,
    lifecycle::{Encoding, ServerId},
};
use tempest_text::{AppliedTransaction, Buffer};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Error,
    Warning,
    Info,
    Hint,
}
impl Severity {
    pub fn from_protocol(value: Option<u32>) -> Self {
        match value {
            Some(2) => Self::Warning,
            Some(3) => Self::Info,
            Some(4) => Self::Hint,
            _ => Self::Error,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Error => "Error",
            Self::Warning => "Warning",
            Self::Info => "Information",
            Self::Hint => "Hint",
        }
    }
    pub fn icon(self) -> &'static str {
        match self {
            Self::Error => "icons/circle-x.svg",
            Self::Warning => "icons/triangle-exclamation-point.svg",
            Self::Info => "icons/info.svg",
            Self::Hint => "icons/lightbulb.svg",
        }
    }
    pub fn color(self, colors: &Colors) -> Color {
        match self {
            Self::Error => colors.diag_error,
            Self::Warning => colors.diag_warning,
            Self::Info => colors.diag_info,
            Self::Hint => colors.diag_hint,
        }
    }
    pub fn decoration_style(self) -> Underline {
        match self {
            Self::Error | Self::Warning => Underline::Wavy,
            Self::Info => Underline::Straight,
            Self::Hint => Underline::Dotted,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Underline {
    Wavy,
    Straight,
    Dotted,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub server: ServerId,
    pub range: Range<usize>,
    pub severity: Severity,
    pub unnecessary: bool,
    pub deprecated: bool,
    pub source: Option<String>,
    pub code: Option<String>,
    pub message: String,
}
impl Diagnostic {
    pub fn header_detail(&self) -> String {
        [self.source.as_deref(), self.code.as_deref()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ")
    }

    pub fn local(
        server: ServerId,
        range: Range<usize>,
        severity: Severity,
        source: &str,
        code: Option<String>,
        message: String,
    ) -> Self {
        Self {
            server,
            range,
            severity,
            unnecessary: false,
            deprecated: false,
            source: Some(source.into()),
            code,
            message,
        }
    }
}
#[derive(Default)]
pub struct Diagnostics {
    pub entries: Arc<Vec<Diagnostic>>,
    pub revision: u64,
}
impl Diagnostics {
    /// The owning document supplies its canonical key and local version before this boundary.
    pub fn receive(
        &mut self,
        batch: Batch,
        local: u64,
        current: u64,
        buffer: &Buffer,
        encoding: Encoding,
    ) -> bool {
        if batch.version.is_some() && local != current {
            return false;
        }
        let mut entries: Vec<_> = self
            .entries
            .iter()
            .filter(|d| d.server != batch.server)
            .cloned()
            .collect();
        entries.extend(batch.diagnostics.into_iter().map(|d| {
            let start = encoding.byte(buffer, d.range.start);
            let end = encoding.byte(buffer, d.range.end).max(start);
            Diagnostic {
                server: batch.server,
                range: start..end,
                severity: Severity::from_protocol(d.severity),
                unnecessary: d.tags.contains(&1),
                deprecated: d.tags.contains(&2),
                source: d.source,
                code: d.code.map(|code| match code {
                    serde_json::Value::String(text) => text,
                    other => other.to_string(),
                }),
                message: d.message,
            }
        }));
        entries.sort_by_key(|d| (d.range.start, d.severity, d.server.0));
        self.entries = Arc::new(entries);
        self.revision = self.revision.wrapping_add(1);
        true
    }
    pub fn edited(&mut self, records: &[AppliedTransaction]) {
        if self.entries.is_empty() {
            return;
        }
        let entries = Arc::make_mut(&mut self.entries);
        let mut changed = false;
        for record in records {
            for edit in &record.edits {
                for d in entries.iter_mut() {
                    let shift = |byte: usize| edit.new_range.end + (byte - edit.old_range.end);
                    if d.range.end <= edit.old_range.start {
                        continue;
                    }
                    let before = d.range.clone();
                    if d.range.start >= edit.old_range.end {
                        d.range = shift(d.range.start)..shift(d.range.end);
                    } else {
                        if d.range.start >= edit.old_range.start {
                            d.range.start = edit.new_range.end;
                        }
                        d.range.end = if d.range.end > edit.old_range.end {
                            shift(d.range.end)
                        } else {
                            edit.old_range.start
                        };
                    }
                    changed |=
                        d.range != before || edit.old_end_position.row != edit.new_end_position.row;
                }
                let before = entries.len();
                entries.retain(|d| {
                    d.range.start <= d.range.end
                        && (!d.range.is_empty() || edit.old_range.is_empty())
                });
                changed |= entries.len() != before;
            }
        }
        if changed {
            // A zero-width diagnostic at the insertion point can stay put
            // while a diagnostic starting at the same byte shifts forward.
            if !entries.is_sorted_by_key(|diagnostic| diagnostic.range.start) {
                entries.sort_by_key(|diagnostic| diagnostic.range.start);
            }
            self.revision = self.revision.wrapping_add(1);
        }
    }
    pub fn remove_server(&mut self, server: ServerId) {
        Arc::make_mut(&mut self.entries).retain(|d| d.server != server);
        self.revision = self.revision.wrapping_add(1);
    }
    pub fn clear(&mut self) {
        self.entries = Arc::default();
        self.revision = self.revision.wrapping_add(1);
    }

    pub(crate) fn retain_servers(&mut self, servers: &[ServerId]) {
        if self
            .entries
            .iter()
            .all(|row| !servers.contains(&row.server))
        {
            self.clear();
            return;
        }
        if self
            .entries
            .iter()
            .any(|row| !servers.contains(&row.server))
        {
            Arc::make_mut(&mut self.entries).retain(|row| servers.contains(&row.server));
            self.revision = self.revision.wrapping_add(1);
        }
    }

    /// Replaces one local producer's diagnostics in document byte coordinates.
    pub fn receive_local(
        &mut self,
        server: ServerId,
        mut entries: Vec<Diagnostic>,
        local: u64,
        current: u64,
    ) -> bool {
        if local != current {
            return false;
        }
        for entry in &mut entries {
            entry.server = server;
        }
        let merged = Arc::make_mut(&mut self.entries);
        merged.retain(|entry| entry.server != server);
        merged.append(&mut entries);
        merged.sort_by_key(|entry| (entry.range.start, entry.severity, entry.server.0));
        self.revision = self.revision.wrapping_add(1);
        true
    }
}
pub fn gutter_marker(entries: &[Diagnostic], buffer: &Buffer, line: usize) -> Option<Severity> {
    entries
        .iter()
        .filter(|d| {
            buffer.byte_to_line(d.range.start) <= line
                && buffer.byte_to_line(d.range.end.saturating_sub(1).max(d.range.start)) >= line
        })
        .map(|d| d.severity)
        .min()
}
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub document: DocumentId,
    pub version: u64,
    pub diagnostic: Diagnostic,
    pub related: Vec<Diagnostic>,
    pub bounds: Rect,
}
#[derive(Default)]
pub struct Hover {
    target: Option<Target>,
    word: Option<super::hover::WordKey>,
    caret_anchored: bool,
    since: u64,
    left: Option<u64>,
    visible: bool,
}
impl Hover {
    pub fn point(&mut self, target: Option<Target>, over_card: bool, now: u64) -> bool {
        self.point_at(target, None, over_card, now)
    }
    pub fn point_at(
        &mut self,
        target: Option<Target>,
        word: Option<super::hover::WordKey>,
        over_card: bool,
        now: u64,
    ) -> bool {
        if self.caret_anchored {
            return false;
        }
        if over_card && self.visible {
            self.left = None;
            return false;
        }
        if target.is_some() || word.is_some() {
            let same_word = word.is_some() && self.word == word;
            let same_target = match (&self.target, &target) {
                (Some(old), Some(target)) => {
                    old.document == target.document
                        && old.version == target.version
                        && old.diagnostic == target.diagnostic
                        && old.related == target.related
                }
                (None, None) => true,
                (Some(_), None) => same_word,
                _ => false,
            };
            let same = same_target && self.word == word;
            if !same {
                self.since = now;
                self.visible = false;
            }
            let schedule = !same;
            if target.is_some() || !same_word {
                self.target = target;
            }
            self.word = word;
            self.left = None;
            return schedule;
        } else if (self.target.is_some() || self.word.is_some()) && self.left.is_none() {
            self.left = Some(now);
            return true;
        }
        false
    }
    pub fn tick(&mut self, now: u64, delay: u64, hide_delay: u64) {
        if self
            .left
            .is_some_and(|left| now.saturating_sub(left) >= hide_delay)
        {
            self.hide();
        } else if self.left.is_none()
            && (self.target.is_some() || self.word.is_some())
            && now.saturating_sub(self.since) >= delay
        {
            self.visible = true;
        }
    }
    pub fn hide(&mut self) {
        *self = Self::default();
    }
    pub fn hide_on_scroll(&mut self) {
        if !self.caret_anchored {
            self.hide();
        }
    }
    pub fn target(&self) -> Option<&Target> {
        self.target.as_ref()
    }
    pub fn visible(&self) -> Option<&Target> {
        self.target.as_ref().filter(|_| self.visible)
    }
    pub fn shown(&self) -> bool {
        self.visible
    }
    pub fn word(&self) -> Option<&super::hover::WordKey> {
        self.word.as_ref()
    }
    pub fn caret_anchored(&self) -> bool {
        self.caret_anchored
    }
    pub fn show_at_caret(
        &mut self,
        target: Option<Target>,
        word: Option<super::hover::WordKey>,
        now: u64,
    ) {
        self.hide();
        self.target = target;
        self.word = word;
        self.since = now;
        self.visible = true;
        self.caret_anchored = true;
    }
    pub fn remove_word(&mut self) {
        self.word = None;
        if self.target.is_none() {
            self.hide();
        }
    }
    pub fn remove_target(&mut self) {
        self.target = None;
        if self.word.is_none() {
            self.hide();
        }
    }
}
pub fn place_hover(
    anchor: Rect,
    panel: [f32; 2],
    viewport: [f32; 2],
    offset: f32,
    gap: f32,
    margin: f32,
) -> [f32; 2] {
    super::tooltip::place(
        Rect {
            x: anchor.x - offset,
            ..anchor
        },
        panel,
        viewport,
        gap,
        margin,
    )
}
#[derive(Debug, PartialEq, Eq)]
pub struct Piece {
    pub text: String,
    pub code: bool,
}
/// Keep the server's quotes and whitespace; quoted type names get the code face.
pub fn message_pieces(line: &str) -> Vec<Piece> {
    let mut pieces = Vec::new();
    let mut start = 0;
    let mut quoted = None;
    let mut escaped = false;
    for (i, c) in line.char_indices() {
        if let Some(quote) = quoted {
            if c == quote && !escaped {
                pieces.push(Piece {
                    text: line[start..i + c.len_utf8()].into(),
                    code: true,
                });
                start = i + c.len_utf8();
                quoted = None;
            }
            escaped = c == '\\' && !escaped;
        } else if matches!(c, '\'' | '"' | '\u{60}')
            && !line[..i]
                .chars()
                .next_back()
                .is_some_and(|previous| previous.is_alphanumeric() || previous == '_')
        {
            if start < i {
                pieces.push(Piece {
                    text: line[start..i].into(),
                    code: false,
                });
            }
            start = i;
            quoted = Some(c);
            escaped = false;
        } else if c.is_whitespace() {
            pieces.push(Piece {
                text: line[start..i + c.len_utf8()].into(),
                code: false,
            });
            start = i + c.len_utf8();
        }
    }
    if start < line.len() {
        pieces.push(Piece {
            text: line[start..].into(),
            code: false,
        });
    }
    pieces
}
#[cfg(test)]
mod tests;

#[cfg(test)]
thread_local! {
    static ROW_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static DIAGNOSTIC_ENTRY_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static DIAGNOSTIC_ROW_INTERSECTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static HIDDEN_SEVERITY_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn visit_hidden_severity() {
    #[cfg(test)]
    HIDDEN_SEVERITY_VISITS.set(HIDDEN_SEVERITY_VISITS.get() + 1);
}

pub(crate) fn hidden_severity(
    entries: &[Diagnostic],
    header: &[Diagnostic],
    hidden: Range<usize>,
) -> Option<Severity> {
    // Any range that starts before the hidden bytes and reaches them also
    // intersects the visible header. Reuse its already-collected entries.
    let crossing = header.iter().filter_map(|diagnostic| {
        visit_hidden_severity();
        (diagnostic.range.end > hidden.start).then_some(diagnostic.severity)
    });
    let first = entries.partition_point(|diagnostic| {
        visit_hidden_severity();
        diagnostic.range.start < hidden.start
    });
    let inside = entries[first..]
        .iter()
        .take_while(|diagnostic| {
            visit_hidden_severity();
            diagnostic.range.start < hidden.end
        })
        .map(|diagnostic| diagnostic.severity);
    crossing.chain(inside).min()
}

/// Collect intersecting decorations for one contiguous viewport.
pub fn visible_diagnostics(
    entries: &[Diagnostic],
    buffer: &Buffer,
    visible: Range<usize>,
) -> Vec<Vec<Diagnostic>> {
    visible_diagnostics_in_runs(entries, buffer, &[visible])
}

/// Scan entries once. Seek to the first visible run each diagnostic can
/// intersect, then visit only rows in those intersections.
pub(crate) fn visible_diagnostics_in_runs(
    entries: &[Diagnostic],
    buffer: &Buffer,
    runs: &[Range<usize>],
) -> Vec<Vec<Diagnostic>> {
    let mut count = 0;
    let offsets = runs
        .iter()
        .map(|run| {
            let offset = count;
            count += run.len();
            offset
        })
        .collect::<Vec<_>>();
    let mut rows = vec![Vec::new(); count];
    for d in entries {
        #[cfg(test)]
        {
            ROW_VISITS.with(|visits| visits.set(visits.get() + 1));
            DIAGNOSTIC_ENTRY_VISITS.with(|visits| visits.set(visits.get() + 1));
        }
        let start = buffer.byte_to_line(d.range.start);
        let end = buffer.byte_to_line(d.range.end.saturating_sub(1).max(d.range.start)) + 1;
        let first = runs.partition_point(|run| run.end <= start);
        for (run, &offset) in runs[first..]
            .iter()
            .zip(&offsets[first..])
            .take_while(|(run, _)| run.start < end)
        {
            let from = offset + start.max(run.start) - run.start;
            let to = offset + end.min(run.end) - run.start;
            for row in &mut rows[from..to] {
                #[cfg(test)]
                DIAGNOSTIC_ROW_INTERSECTIONS.with(|visits| visits.set(visits.get() + 1));
                row.push(d.clone());
            }
        }
    }
    rows
}

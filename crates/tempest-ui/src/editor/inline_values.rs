use std::{collections::BTreeMap, rc::Rc};

use gpui::{App, Bounds, Pixels, SharedString, TextAlign, TextRun, Window, fill, point, size};
use tempest_syntax::scope::InlineLines;
use tempest_text::Utf16Point;

use super::{EditorElement, Layout, fold_zoom, inlays};
use crate::{
    foundation::Foundation,
    state::{debug::Ticket, documents::DocumentId, inline_values::InlineValue},
    theme_adapter::{ThemeAdapter, color, length},
};

const MAX_LABEL_CHARS: usize = 120;

struct Label {
    text: SharedString,
    runs: Vec<(usize, bool)>,
}

impl Label {
    fn new(names: &[String], values: &BTreeMap<String, InlineValue>) -> Option<Self> {
        let mut text = String::new();
        let mut runs = Vec::new();
        for (name, value) in names
            .iter()
            .filter_map(|name| Some((name, values.get(name)?)))
        {
            if !text.is_empty() {
                text.push_str(", ");
                runs.push((2, false));
            }
            let start = text.len();
            text.push_str(name);
            text.push_str(" = ");
            text.push_str(&value.text);
            runs.push((text.len() - start, value.changed));
        }
        if text.is_empty() {
            return None;
        }
        let mut chars = text.char_indices();
        if let Some((end, _)) = chars.nth(MAX_LABEL_CHARS - 1)
            && chars.next().is_some()
        {
            text.truncate(end);
            text.push('…');
            let mut remaining = end;
            runs.retain_mut(|(len, _)| {
                *len = (*len).min(remaining);
                remaining -= *len;
                *len > 0
            });
            runs.push(('…'.len_utf8(), false));
        }
        Some(Self {
            text: text.into(),
            runs,
        })
    }
}

pub(crate) struct Labels {
    ticket: Ticket,
    document: DocumentId,
    version: u64,
    rows: BTreeMap<usize, Label>,
}

impl Foundation {
    pub(crate) fn refresh_inline_value_labels(&mut self) {
        let values = &self.debug.controller.inline_values;
        let ready = values.ready();
        let Some(frame) = ready.or_else(|| values.shown().map(|set| &set.frame)) else {
            self.debug.inline_labels = None;
            return;
        };
        let Some(doc) = self.documents.active().filter(|doc| {
            doc.matches_file_path(&frame.path)
                || self
                    .debug
                    .canonical_pause
                    .as_ref()
                    .is_some_and(|(key, line)| {
                        !doc.is_diff()
                            && doc.key() == Some(key)
                            && *line == frame.line
                            && self.debug.controller.paused_location().is_some_and(
                                |(path, line)| path == frame.path && line == frame.line,
                            )
                    })
        }) else {
            return;
        };
        let (ticket, document, version) = (frame.ticket, doc.id, doc.version);
        if self.debug.inline_labels.as_ref().is_some_and(|labels| {
            (labels.ticket, labels.document, labels.version) == (ticket, document, version)
        }) {
            return;
        }
        let Some((source, buffer, tree)) = doc
            .key()
            .zip(doc.buffer.as_ref())
            .zip(doc.syntax.tree(version))
            .map(|((source, buffer), tree)| (source, buffer, tree))
        else {
            return;
        };
        let row = frame.line as usize - 1;
        let position = Utf16Point {
            row,
            column: frame.column.saturating_sub(1) as usize,
        };
        let lines = (row < buffer.line_count())
            .then(|| {
                tempest_syntax::scope::inline_value_lines(
                    tree,
                    buffer,
                    buffer.utf16_position_to_byte(position),
                )
            })
            .flatten();
        let (key_line, lines) = lines.map_or(
            (row as u32, Vec::new()),
            |InlineLines { key_line, lines }| (key_line, lines),
        );
        if ready.is_some() {
            self.debug
                .controller
                .inline_values
                .publish(source.path().to_owned(), key_line);
        }
        let Some(set) = self.debug.controller.inline_values.shown() else {
            return;
        };
        self.debug.inline_labels = Some(Rc::new(Labels {
            ticket,
            document,
            version,
            rows: lines
                .into_iter()
                .filter_map(|(row, names)| Some((row as usize, Label::new(&names, &set.values)?)))
                .collect(),
        }));
    }
}

impl EditorElement {
    pub(super) fn paint_inline_values(
        &self,
        layout: &Layout,
        text_bounds: Bounds<Pixels>,
        a: &ThemeAdapter,
        window: &mut Window,
        cx: &mut App,
    ) {
        if !self.primary || self.usages.preview.is_some() || self.marked.is_some() {
            return;
        }
        let owner = self.owner.read(cx);
        let Some(labels) = owner
            .debug
            .inline_labels
            .as_ref()
            .filter(|labels| {
                owner.settings.debugger_inline_values
                    && labels.document == self.document
                    && labels.version == self.version.0
                    && owner
                        .debug
                        .controller
                        .inline_values
                        .shown()
                        .is_some_and(|set| set.frame.ticket == labels.ticket)
            })
            .cloned()
        else {
            return;
        };
        if labels.rows.is_empty() {
            return;
        }
        let author_row = owner
            .inline_author_hint(
                self.document,
                &self.buffer,
                self.version.0,
                &self.selections,
            )
            .map(|(row, _)| row);
        let viewport = self.viewport.borrow();
        let style = &a.scales.typography.code_sm;
        let font = a.font(true, style, false);
        let zoom = fold_zoom(a);
        let height = (style.line * zoom).min(layout.line_height);
        let pad = length(a.scales.metric.inlay_hint_pad_x);
        let background = color(a.theme.color.editor_inlay_hint_background);
        for row in &layout.rows {
            if !row.ends_line || author_row == Some(row.index) {
                continue;
            }
            let Some(label) = labels.rows.get(&row.index) else {
                continue;
            };
            let right = if let Some(header) = &row.header {
                f32::from(header.placeholder.right())
            } else {
                let Some(part) = row.parts.last().filter(|part| part.source.end == row.len) else {
                    continue;
                };
                row.inlays
                    .last()
                    .map_or(0., inlays::Pill::right)
                    .max(part.x + f32::from(part.text.width()))
            };
            let origin = text_bounds.origin
                + point(
                    length(right + a.scales.metric.inlay_hint_gap - viewport.x),
                    length(layout.top + row.display as f32 * layout.line_height - viewport.y),
                );
            if origin.x >= text_bounds.right() {
                continue;
            }
            let runs: Vec<_> = label
                .runs
                .iter()
                .map(|&(len, changed)| TextRun {
                    len,
                    font: font.clone(),
                    color: color(if changed {
                        a.theme.color.debug_inline_value_changed
                    } else {
                        a.theme.color.debug_inline_value
                    }),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                })
                .collect();
            let shaped = window.text_system().shape_line(
                label.text.clone(),
                length(style.size * zoom),
                &runs,
                None,
            );
            let bounds = Bounds::new(
                origin + point(length(0.), length((layout.line_height - height) / 2.)),
                size(shaped.width + pad * 2., length(height)),
            );
            let radius =
                length(a.scales.radius.full).min(bounds.size.width.min(bounds.size.height) / 2.);
            window.paint_quad(fill(bounds, background).corner_radii(radius));
            let text_origin = bounds.origin + point(pad, length(0.));
            shaped
                .paint(
                    text_origin,
                    length(height),
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                )
                .expect("inline value glyph paint");
            #[cfg(test)]
            crate::inline_values_tests::observe(
                row.index,
                row.display,
                right,
                point(text_bounds.origin.x + length(right - viewport.x), origin.y),
                text_origin,
                &shaped,
                &runs,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_values_labels_are_capped_without_splitting_utf8_runs() {
        let values = BTreeMap::from([
            (
                "first".into(),
                InlineValue {
                    text: "é".repeat(60),
                    changed: true,
                },
            ),
            (
                "second".into(),
                InlineValue {
                    text: "界".repeat(60),
                    changed: false,
                },
            ),
        ]);
        let label = Label::new(&["first".into(), "second".into()], &values).unwrap();
        assert_eq!(label.text.chars().count(), MAX_LABEL_CHARS);
        assert!(label.text.ends_with('…'));
        let mut end = 0;
        for (len, _) in label.runs {
            end += len;
            assert!(label.text.is_char_boundary(end));
        }
        assert_eq!(end, label.text.len());
    }
}

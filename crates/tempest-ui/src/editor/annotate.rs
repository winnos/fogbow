//! The leftmost editor strip and its cancellable Git reads.
use std::{borrow::Cow, cell::Cell, rc::Rc};

use tempest_git::BlameOptions;

use super::*;
use crate::{
    git::ReadOutcome,
    state::{
        analysis::Passive,
        anchored::Side,
        annotate::{self, Lane, PAUSED_TEXT, Read, Source, UNCOMMITTED_TEXT},
        git::Repo,
        git_window::Tab,
        tooltip::{Content, Rect},
    },
    theme_adapter::shadow,
};

pub(crate) fn split(bounds: Bounds<Pixels>, width: Pixels) -> (Bounds<Pixels>, Bounds<Pixels>) {
    let width = width.min(bounds.size.width).max(Pixels::ZERO);
    (
        Bounds::new(bounds.origin, size(width, bounds.size.height)),
        Bounds::new(
            bounds.origin + point(width, Pixels::ZERO),
            size(bounds.size.width - width, bounds.size.height),
        ),
    )
}

impl Foundation {
    pub(crate) fn toggle_annotate(&mut self, cx: &mut Context<Self>) {
        let Some(doc) = self
            .documents
            .active
            .and_then(|id| self.documents.get_mut(id))
        else {
            return;
        };
        let on = !doc.annotate.on;
        let generation = doc.annotate.generation + 1;
        doc.annotate = Default::default();
        doc.annotate.generation = generation;
        doc.annotate.on = on;
        doc.annotate.explicit = on;
        self.sync_annotations(cx);
        cx.notify();
    }

    pub(crate) fn annotate_lane_width(&self, doc: &Document, cell: f32, a: &ThemeAdapter) -> f32 {
        let m = &a.scales.metric;
        if doc.annotate.on {
            annotate::lane_width(
                cell,
                m.gutter_annotate_author_chars as usize,
                m.gutter_annotate_pad,
            )
        } else {
            0.
        }
    }

    pub(crate) fn sync_annotations(&mut self, cx: &mut Context<Self>) {
        let (Repo::Ready(repo), Some(session)) = (&self.git.state.repo, &self.git.session) else {
            return;
        };
        let head = repo.head.oid.clone();
        let session_repo = Arc::clone(&session.repo);
        let active = self.documents.active;
        let inline = self.settings.git_annotate_inline_author;
        let mut requests = Vec::new();
        for doc in &mut self.documents.tabs {
            if !(doc.annotate.on || (inline && Some(doc.id) == active)) {
                if doc.annotate.source.is_some() {
                    let generation = doc.annotate.generation;
                    doc.annotate = Default::default();
                    doc.annotate.generation = generation;
                }
                continue;
            }
            let allowed = crate::analysis::document_allows(Passive::GitBlame, doc);
            let Some(path) = doc.key().map(|key| key.path().to_owned()) else {
                continue;
            };
            if !doc.annotate.on && !path.starts_with(session_repo.worktree()) {
                continue;
            }
            let Some(buffer) = doc.buffer.as_ref() else {
                continue;
            };
            let source = Source {
                path,
                head: head.clone(),
                marker_epoch: self.git.marker_epoch,
                save: doc.annotate.saves,
            };
            let state = &mut doc.annotate;
            if Some(doc.id) != active && state.hover.is_some() {
                state.clear_hover();
            }
            if !allowed && !state.explicit {
                state.cancel_detail();
                if state.edited_since_blame && !matches!(state.lane, Lane::Paused) {
                    state.pause_after_edit();
                } else if state.read.as_ref().is_some_and(|read| !read.explicit) {
                    state.cancel_read();
                    state.retry = true;
                    if state.ready().is_none() {
                        state.lane = Lane::Paused;
                    }
                }
                continue;
            }
            if !state.wants_blame(&source, allowed) {
                continue;
            }
            state.cancel_read();
            if state.ready().is_none() {
                state.lane = Lane::Loading;
            }
            state.generation += 1;
            state.source = Some(source.clone());
            state.retry = false;
            requests.push((
                doc.id,
                state.generation,
                std::mem::take(&mut state.explicit),
                source.path,
                buffer.snapshot(),
            ));
        }
        for (id, generation, explicit, path, buffer) in requests {
            let lines = (0..buffer.line_count()).collect();
            let session_repo = Arc::clone(&session_repo);
            #[cfg(test)]
            let before_blame = self.git.before_blame.take();
            let cancel = self.git_read_cancellable(
                move |repo, cancel| {
                    #[cfg(test)]
                    if let Some(before_blame) = before_blame {
                        before_blame();
                    }
                    repo.blame_cancellable(
                        &path,
                        &BlameOptions {
                            contents: Some(buffer.serialize().as_bytes()),
                            ..Default::default()
                        },
                        cancel,
                    )
                },
                move |this, outcome, cx| {
                    if !this
                        .git
                        .session
                        .as_ref()
                        .is_some_and(|session| Arc::ptr_eq(&session.repo, &session_repo))
                    {
                        return;
                    }
                    let Some(doc) = this.documents.get_mut(id) else {
                        return;
                    };
                    let state = &mut doc.annotate;
                    if state.generation != generation {
                        return;
                    }
                    let Some(read) = state.read.take() else {
                        return;
                    };
                    match outcome {
                        ReadOutcome::Done(Ok(blame)) => {
                            state.edited_since_blame = read.lines.contains(&annotate::UNCOMMITTED);
                            state.adopt(
                                doc.version,
                                annotate::mapped_blame(doc.version, blame, read.lines),
                            );
                        }
                        ReadOutcome::Done(Err(error)) => {
                            state.lane = Lane::Failed(format!("Could not annotate file: {error}"));
                        }
                        ReadOutcome::Dropped | ReadOutcome::Cancelled => {
                            state.explicit |= read.explicit;
                            state.retry = true;
                            this.sync_annotations(cx);
                        }
                    }
                    cx.notify();
                },
                cx,
            );
            if let Some(cancel) = cancel {
                self.documents.get_mut(id).unwrap().annotate.read = Some(Read {
                    cancel,
                    explicit,
                    lines,
                });
            }
        }
        self.sync_annotation_hover(cx);
    }

    pub(crate) fn open_commit_in_log(
        &mut self,
        oid: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_log_filters(Default::default(), cx);
        self.show_git_tab(Tab::Log, window, cx);
        self.select_git_log_commit(oid, cx);
    }

    pub(crate) fn inline_author_hint(
        &self,
        id: DocumentId,
        buffer: &Buffer,
        version: u64,
        selections: &SelectionSet,
    ) -> Option<(usize, String)> {
        if !self.settings.git_annotate_inline_author
            || !matches!(self.git.state.repo, Repo::Ready(_))
        {
            return None;
        }
        let doc = self.documents.active().filter(|doc| doc.id == id)?;
        let annotations = doc.annotate.ready()?;
        let line = buffer.byte_to_line(selections.selections[0].head);
        let text = annotate::inline_hint(
            annotations,
            line,
            version,
            selections
                .selections
                .iter()
                .any(|selection| !selection.is_empty()),
            self.power_save(),
        )?;
        Some((line, text))
    }

    pub(crate) fn hover_annotation(
        &mut self,
        id: DocumentId,
        target: Option<(usize, Rect)>,
        cx: &mut Context<Self>,
    ) {
        if self.documents.active != Some(id) {
            return;
        }
        let Some(doc) = self.documents.get_mut(id) else {
            return;
        };
        if doc.annotate.hover == target {
            return;
        }
        if doc.annotate.hover.map(|(line, _)| line) != target.map(|(line, _)| line) {
            doc.annotate.clear_hover();
        }
        doc.annotate.hover = target;
        if target.is_some() {
            self.diagnostic_hover.hide();
            self.sync_annotation_hover(cx);
        }
        cx.notify();
    }

    fn sync_annotation_hover(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.documents.active else {
            return;
        };
        let Some(doc) = self.documents.get(id) else {
            return;
        };
        let Some((line, _)) = doc.annotate.hover else {
            return;
        };
        let Some((commit, _)) = doc.annotate.ready().and_then(|rows| rows.commit(line)) else {
            return;
        };
        if commit.uncommitted
            || !self.analysis_allows(Passive::PointerHover, doc)
            || doc.annotate.details.contains_key(&commit.oid)
            || doc.annotate.detail_read.is_some()
            || doc.annotate.detail_error.as_ref() == Some(&commit.oid)
        {
            return;
        }
        let oid = commit.oid.clone();
        let requested = oid.clone();
        let completed = oid.clone();
        let cancel = self.git_read_cancellable(
            move |repo, cancel| repo.commit_details(&requested, cancel),
            move |this, outcome, cx| {
                let Some(doc) = this.documents.get_mut(id) else {
                    return;
                };
                let state = &mut doc.annotate;
                if matches!(outcome, ReadOutcome::Cancelled)
                    || !state
                        .detail_read
                        .as_ref()
                        .is_some_and(|(pending, _)| *pending == completed)
                {
                    return;
                }
                state.detail_read = None;
                match outcome {
                    ReadOutcome::Done(Ok(details)) => {
                        state.details.insert(completed, details);
                    }
                    ReadOutcome::Done(Err(_)) => state.detail_error = Some(completed),
                    ReadOutcome::Dropped | ReadOutcome::Cancelled => {}
                }
                cx.notify();
            },
            cx,
        );
        self.documents.get_mut(id).unwrap().annotate.detail_read =
            cancel.map(|cancel| (oid, cancel));
    }

    pub(crate) fn render_annotation_hover(&self, a: &ThemeAdapter) -> Option<AnyElement> {
        if self.dialog.is_some() || self.menu.is_some() || self.popup.is_some() {
            return None;
        }
        let doc = self.documents.active()?;
        let (line, mut anchor) = doc.annotate.hover?;
        let (commit, _) = doc.annotate.ready()?.commit(line)?;
        if commit.uncommitted {
            return None;
        }
        let area = self.hover_editor_area()?;
        // The card is placed inside the editor, immediately beside the strip.
        anchor.x = area.x;
        anchor.width = 0.;
        let s = &a.scales;
        let panel = div()
            .id("annotate-hover")
            .debug_selector(|| "annotate-hover".into())
            .max_w(length(s.metric.hovercard_max_width))
            .max_h(length(s.metric.hovercard_max_height))
            .overflow_y_scroll()
            .bg(color(a.theme.color.surface_raised))
            .rounded(length(s.radius.md))
            .border(length(a.theme.shadow.popover.ring.width))
            .border_color(color(a.theme.shadow.popover.ring.color))
            .shadow(shadow(a.theme.shadow.popover))
            .py(length(s.space.step_2))
            .px(length(s.space.step_3))
            .font_family(a.ui_family())
            .text_size(length(s.typography.ui_md.size))
            .line_height(length(s.typography.ui_md.line))
            .text_color(color(a.theme.color.text_primary))
            .flex()
            .flex_col()
            .gap(length(s.space.step_1))
            .child(
                div()
                    .text_color(color(a.theme.color.text_muted))
                    .child(format!(
                        "{} · {} · {}",
                        crate::state::git_view::short_oid(&commit.oid),
                        crate::state::label::single_line(&commit.author_name),
                        annotate::date(commit),
                    )),
            )
            .child(
                div()
                    .debug_selector(|| "annotate-hover-summary".into())
                    .child(commit.summary.clone()),
            )
            .when_some(
                doc.annotate.details.get(&commit.oid).filter(|details| {
                    self.analysis_allows(Passive::PointerHover, doc) && !details.body.is_empty()
                }),
                |panel, details| {
                    panel.child(
                        div()
                            .debug_selector(|| "annotate-hover-body".into())
                            .child(details.body.clone()),
                    )
                },
            );
        Some(
            crate::anchored::AnchoredLayer {
                anchor,
                area,
                prefer: Side::Below,
                gap: s.metric.anchored_gap,
                margin: s.space.step_2,
                bounds: Rc::new(Cell::new(Rect::default())),
                child: panel.into_any_element(),
            }
            .into_any_element(),
        )
    }
}

#[derive(Clone, Copy)]
pub(super) struct CellTarget {
    pub line: usize,
    pub rect: Bounds<Pixels>,
}

pub(super) fn hit(cells: &[CellTarget], position: Point<Pixels>) -> Option<CellTarget> {
    cells
        .iter()
        .copied()
        .find(|cell| cell.rect.contains(&position))
}

pub(super) fn anchor(rect: Bounds<Pixels>) -> Rect {
    Rect {
        x: rect.origin.x.into(),
        y: rect.origin.y.into(),
        width: rect.size.width.into(),
        height: rect.size.height.into(),
    }
}

impl EditorElement {
    pub(super) fn paint_inline_author(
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
        let Some((line, text)) = self.owner.read(cx).inline_author_hint(
            self.document,
            &self.buffer,
            self.version.0,
            &self.selections,
        ) else {
            return;
        };
        let Some(row) = layout
            .rows
            .iter()
            .find(|row| row.index == line && row.ends_line)
        else {
            return;
        };
        let right = if let Some(header) = &row.header {
            f32::from(header.placeholder.right())
        } else {
            let Some(part) = row.parts.last().filter(|part| part.source.end == row.len) else {
                return;
            };
            row.inlays
                .last()
                .map_or(0., inlays::Pill::right)
                .max(part.x + f32::from(part.text.width()))
        };
        let v = self.viewport.borrow();
        let origin = text_bounds.origin
            + point(
                length(right - v.x),
                length(layout.top + row.display as f32 * layout.line_height - v.y),
            );
        if origin.x >= text_bounds.right() {
            return;
        }
        use crate::state::inlay_hints::{Bias, Hint};
        let hint = Hint {
            byte: row.start + row.len,
            label: text.into(),
            kind: tempest_lsp::inlay_hints::Kind::Other,
            bias: Bias::Before,
            pad_left: true,
            pad_right: false,
        };
        inlays::paint(
            &[inlays::Pill::new(&hint, hint.byte, 0., a, window, false)],
            origin,
            layout.line_height,
            a,
            window,
            cx,
        );
        #[cfg(test)]
        crate::annotate_tests::observe_inline_author(line, &hint.label);
    }

    pub(super) fn paint_annotations(
        &self,
        strip: Bounds<Pixels>,
        layout: &Layout,
        a: &ThemeAdapter,
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<CellTarget> {
        if strip.size.width <= Pixels::ZERO {
            return Vec::new();
        }
        let mut targets = Vec::new();
        let mut tooltip = None;
        if let Some(doc) = self.owner.read(cx).documents.get(self.document) {
            let ready = match &doc.annotate.lane {
                Lane::Ready(rows) if rows.version == self.version.0 => Some(rows.clone()),
                Lane::Paused => {
                    tooltip = Some(PAUSED_TEXT.to_owned());
                    None
                }
                Lane::Failed(message) => {
                    tooltip = Some(message.clone());
                    None
                }
                _ => None,
            };
            let ready = ready.as_deref();
            let preview = self.usages.preview.as_ref();
            let lines = ready.map(|rows| {
                if let Some(record) = preview {
                    let mut lines = rows.lines.clone();
                    annotate::carry_rows(&mut lines, std::slice::from_ref(record));
                    Cow::Owned(lines)
                } else {
                    Cow::Borrowed(&rows.lines)
                }
            });
            let c = &a.theme.color;
            let m = &a.scales.metric;
            let line_height = length(layout.line_height);
            let scroll_y = self.viewport.borrow().y;
            let body_top = if layout.sticky.is_empty() {
                strip.top()
            } else {
                strip.top() + length(layout.top) + line_height * layout.sticky.len() as f32
            };
            let body_clip = Bounds::new(
                point(strip.left(), body_top),
                size(
                    strip.size.width,
                    (strip.bottom() - body_top).max(Pixels::ZERO),
                ),
            );
            let selection = self.selections.selections[0].range();
            let one_line = self.buffer.byte_to_line(selection.start)
                == self.buffer.byte_to_line(selection.end);
            let mut paint_row = |row: CellTarget,
                                 clip: Bounds<Pixels>,
                                 caret: bool,
                                 sticky: bool,
                                 continuation: bool,
                                 window: &mut Window,
                                 cx: &mut App| {
                let index = lines
                    .as_ref()
                    .and_then(|lines| lines.get(row.line))
                    .copied();
                let commit = ready.zip(index).and_then(|(ready, index)| {
                    Some((ready.commits.get(index)?, ready.ages[index]))
                });
                let colors = commit.and_then(|(_, age)| match age {
                    1 => Some((c.annotate_age_1, c.annotate_tint_1)),
                    2 => Some((c.annotate_age_2, c.annotate_tint_2)),
                    3 => Some((c.annotate_age_3, c.annotate_tint_3)),
                    4 => Some((c.annotate_age_4, c.annotate_tint_4)),
                    5 => Some((c.annotate_age_5, c.annotate_tint_5)),
                    _ => None,
                });
                window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
                    if let Some(fill_ink) = if caret {
                        Some(c.editor_current_line)
                    } else {
                        colors
                            .map(|(_, tint)| tint)
                            .or(sticky.then_some(c.editor_sticky_background))
                    } {
                        window.paint_quad(fill(row.rect, color(fill_ink)));
                    }
                    if ready.is_some() && !continuation {
                        let ink = color(if caret {
                            colors.map_or(c.text_secondary, |(age, _)| age)
                        } else {
                            c.text_secondary
                        });
                        #[cfg(test)]
                        if self.primary {
                            crate::annotate_tests::observe_ink(row.line, ink);
                        }
                        let pad = length(m.gutter_annotate_pad);
                        let mut chars = m.gutter_annotate_author_chars as usize;
                        let text_width = row.rect.size.width - pad * 2.;
                        let label = loop {
                            let text = commit.map_or_else(
                                || UNCOMMITTED_TEXT.into(),
                                |(commit, _)| annotate::row_text(commit, chars),
                            );
                            let label = shape(text, ink, a, window);
                            if label.width() <= text_width
                                || chars == 0
                                || commit.is_none_or(|(_, age)| age == 0)
                            {
                                break label;
                            }
                            chars -= 1;
                        };
                        label
                            .paint(
                                row.rect.origin + point(pad, Pixels::ZERO),
                                line_height,
                                TextAlign::Left,
                                None,
                                window,
                                cx,
                            )
                            .expect("annotation row paint");
                    }
                });
                let rect = row.rect.intersect(&clip);
                if rect.size.height > Pixels::ZERO {
                    #[cfg(test)]
                    if self.primary {
                        crate::annotate_tests::observe_cell(row.line, rect, sticky, continuation);
                    }
                    targets.push(CellTarget { rect, ..row });
                }
            };
            for row in &layout.rows {
                let y = strip.origin.y
                    + length(layout.top + row.display as f32 * layout.line_height - scroll_y);
                paint_row(
                    CellTarget {
                        line: row.index,
                        rect: Bounds::new(
                            point(strip.origin.x, y),
                            size(strip.size.width, line_height),
                        ),
                    },
                    body_clip,
                    row.display == layout.caret_display && one_line,
                    false,
                    row.continuation,
                    window,
                    cx,
                );
            }
            for (i, header) in layout.sticky.iter().enumerate() {
                let mut byte = header.byte;
                if let Some(record) = preview {
                    for edit in &record.edits {
                        byte = crate::state::editor_groups::shift_anchor(byte, edit);
                    }
                }
                let y = strip.origin.y + length(layout.top) + line_height * i as f32;
                paint_row(
                    CellTarget {
                        line: self.buffer.byte_to_line(byte.min(self.buffer.len_bytes())),
                        rect: Bounds::new(
                            point(strip.origin.x, y),
                            size(strip.size.width, line_height),
                        ),
                    },
                    strip,
                    false,
                    true,
                    false,
                    window,
                    cx,
                );
            }
            if !layout.sticky.is_empty() {
                let border = length(a.scales.border.hairline);
                window.paint_quad(fill(
                    Bounds::new(
                        point(strip.left(), body_top - border),
                        size(strip.size.width, border),
                    ),
                    color(c.editor_sticky_separator),
                ));
            }
        }
        if self.primary
            && let Some(message) = tooltip
        {
            self.owner.update(cx, |this, _| {
                this.tooltips.anchor_bounds(
                    "annotate-status".into(),
                    Content::Text(message),
                    strip,
                );
            });
        }
        targets
    }
}

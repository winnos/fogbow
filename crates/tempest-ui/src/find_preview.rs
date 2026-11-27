//! Read-only source context for the selected Find occurrence.
use crate::{
    find_window::Focus,
    foundation::Foundation,
    state::{
        dock::ToolWindowId,
        documents::DocumentId,
        editor::{display_byte, expand_tabs},
        find_results::{
            FileNode, FindSession, Occurrence, OccurrenceKey, Row, RowKey, SessionId, UsageValidity,
        },
    },
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{prelude::*, *};
use std::{
    collections::VecDeque,
    hash::{DefaultHasher, Hasher},
    ops::Range,
    path::{Path, PathBuf},
};
use tempest_project::FileFingerprint;
use tempest_text::Buffer;

const MAX_FILE_BYTES: usize = 16 * 1024 * 1024;
const CACHE_FILES: usize = 8;
const CACHE_BYTES: usize = MAX_FILE_BYTES;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Target {
    root: PathBuf,
    session: SessionId,
    epoch: u64,
    hit: OccurrenceKey,
    open: Option<(DocumentId, u64)>,
    overlay: Option<(DocumentId, u64)>,
    fingerprint: Option<FileFingerprint>,
    usage: bool,
    unresolved: bool,
}

impl Target {
    fn disk_key(&self) -> DiskKey {
        DiskKey {
            path: self.root.join(&self.hit.path),
            revision: match (self.fingerprint, self.overlay) {
                (Some(fingerprint), _) => DiskRevision::Fingerprint(fingerprint),
                (_, Some((id, version))) => DiskRevision::Overlay(id, version),
                _ => DiskRevision::Run(self.session, self.epoch),
            },
        }
    }
}

#[derive(PartialEq, Eq)]
enum DiskRevision {
    Fingerprint(FileFingerprint),
    Overlay(DocumentId, u64),
    Run(SessionId, u64),
}

#[derive(PartialEq, Eq)]
struct DiskKey {
    path: PathBuf,
    revision: DiskRevision,
}

#[derive(Default)]
pub(crate) struct Cache {
    files: VecDeque<(DiskKey, Buffer)>,
    bytes: usize,
}

impl Cache {
    fn get(&mut self, key: &DiskKey) -> Option<Buffer> {
        let index = self.files.iter().position(|(cached, _)| cached == key)?;
        let entry = self.files.remove(index).unwrap();
        let snapshot = entry.1.snapshot();
        self.files.push_front(entry);
        Some(snapshot)
    }

    fn insert(&mut self, key: DiskKey, buffer: Buffer) {
        let bytes = buffer.len_bytes();
        if bytes > CACHE_BYTES {
            return;
        }
        if let Some(index) = self
            .files
            .iter()
            .position(|(cached, _)| cached.path == key.path)
        {
            let (_, previous) = self.files.remove(index).unwrap();
            self.bytes -= previous.len_bytes();
        }
        while self.files.len() >= CACHE_FILES || self.bytes + bytes > CACHE_BYTES {
            let (_, evicted) = self.files.pop_back().unwrap();
            self.bytes -= evicted.len_bytes();
        }
        self.files.push_front((key, buffer));
        self.bytes += bytes;
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.files.len()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Unavailable {
    Changed,
    Unreadable,
}

pub(crate) struct Source {
    pub buffer: Buffer,
    pub lines: Range<usize>,
    trusted_revision: bool,
}

#[derive(Default)]
pub(crate) struct Host {
    pub visible: bool,
    pub(crate) target: Option<Target>,
    pub(crate) source: Option<Result<Source, Unavailable>>,
    pending: Option<Task<()>>,
    pub(crate) cache: Cache,
    pub(crate) scroll: UniformListScrollHandle,
    #[cfg(test)]
    pub(crate) built_rows: std::cell::Cell<usize>,
}

impl Foundation {
    fn find_preview_selection(
        &self,
    ) -> Option<(&FindSession, &OccurrenceKey, &FileNode, &Occurrence)> {
        let session = self.find_window.window.active()?;
        let selected = session.selected.as_ref()?;
        let RowKey::Occurrence(hit) = selected else {
            return None;
        };
        let Row::Occurrence(file, occurrence) =
            session.tree.row(session.tree.index_of(selected)?)?
        else {
            return None;
        };
        Some((session, hit, file, occurrence))
    }

    fn find_preview_target(&self) -> Option<Target> {
        let (session, hit, file, occurrence) = self.find_preview_selection()?;
        let root = self.find_window.root.as_ref()?;
        let path = root.join(&file.path);
        let open =
            self.documents.tabs.iter().find(|doc| {
                doc.view.is_none() && doc.buffer.is_some() && doc.matches_file_path(&path)
            });
        Some(Target {
            root: root.clone(),
            session: session.id,
            // A replacement-only refresh keeps the selected source revision.
            epoch: if file.fingerprint.is_some() || file.overlay_version.is_some() {
                0
            } else {
                session.run.epoch
            },
            hit: hit.clone(),
            open: open.map(|doc| (doc.id, doc.version)),
            overlay: file.overlay_version,
            fingerprint: file.fingerprint,
            usage: matches!(
                session.source,
                crate::state::find_results::Source::Usages(_)
            ),
            unresolved: occurrence.usage_validity == UsageValidity::Unreadable,
        })
    }

    pub(crate) fn sync_find_preview(&mut self, width: Pixels, cx: &mut Context<Self>) {
        let a = cx.global::<ThemeAdapter>();
        let metric = &a.scales.metric;
        let visible = self.dock.showing(ToolWindowId::Find)
            && self.tool_window_width(ToolWindowId::Find, width, a)
                >= length(metric.find_window_tree_width + metric.find_window_preview_min_width);
        let target = visible.then(|| self.find_preview_target()).flatten();
        let preview = &mut self.find_window.preview;
        preview.visible = visible;
        if target.is_none() && self.find_window.focus == Focus::Preview {
            self.find_window.focus = Focus::Tree;
        }
        if preview.target == target {
            return;
        }
        preview.pending.take();
        preview.source = None;
        preview.scroll = UniformListScrollHandle::new();
        preview.target.clone_from(&target);
        let Some(target) = target else {
            return;
        };
        if target.unresolved {
            preview.source = Some(Err(Unavailable::Unreadable));
            return;
        }
        if let Some((id, _)) = target.open {
            let buffer = self
                .documents
                .get(id)
                .unwrap()
                .buffer
                .as_ref()
                .unwrap()
                .snapshot();
            self.adopt_find_preview(&target, Ok(buffer), cx);
            return;
        }
        let key = target.disk_key();
        if let Some(buffer) = preview.cache.get(&key) {
            self.adopt_find_preview(&target, Ok(buffer), cx);
            return;
        }
        let root = target.root.clone();
        let path = key.path;
        let fingerprint = target.fingerprint;
        let usage = target.usage;
        preview.pending = Some(cx.spawn(async move |view, cx| {
            let loaded = cx
                .background_executor()
                .spawn(async move { read_source(&root, &path, fingerprint, usage) })
                .await;
            let _ = view.update(cx, |view, cx| view.finish_find_preview(target, loaded, cx));
        }));
    }

    pub(crate) fn finish_find_preview(
        &mut self,
        target: Target,
        loaded: Result<Buffer, Unavailable>,
        cx: &mut Context<Self>,
    ) {
        if self.find_window.preview.target.as_ref() != Some(&target)
            || !self.dock.showing(ToolWindowId::Find)
            || self.find_preview_target().as_ref() != Some(&target)
        {
            return;
        }
        self.find_window.preview.pending.take();
        if let Ok(buffer) = &loaded {
            self.find_window
                .preview
                .cache
                .insert(target.disk_key(), buffer.snapshot());
        }
        self.adopt_find_preview(&target, loaded, cx);
        cx.notify();
    }

    fn adopt_find_preview(
        &mut self,
        target: &Target,
        loaded: Result<Buffer, Unavailable>,
        cx: &App,
    ) {
        let Some((_, _, _, occurrence)) = self.find_preview_selection() else {
            return;
        };
        let context = cx
            .global::<ThemeAdapter>()
            .scales
            .metric
            .find_window_preview_context_rows as usize;
        let source = loaded.and_then(|buffer| {
            let trusted_revision = match target.open {
                Some(version) => target.overlay == Some(version),
                None => target.fingerprint.is_some(),
            };
            if !trusted_revision && !same_occurrence(&buffer, occurrence, target) {
                return Err(Unavailable::Changed);
            }
            if buffer.slice(occurrence.range.clone()).is_err() {
                return Err(Unavailable::Changed);
            }
            let line = buffer.byte_to_line(occurrence.range.start);
            let lines = line.saturating_sub(context)..(line + context + 1).min(buffer.line_count());
            self.find_window
                .preview
                .scroll
                .scroll_to_item_strict(line - lines.start, ScrollStrategy::Center);
            Ok(Source {
                buffer,
                lines,
                trusted_revision,
            })
        });
        self.find_window.preview.source = Some(source);
    }

    pub(crate) fn scroll_find_preview(&self, key: &str, cx: &mut Context<Self>) {
        let scroll = self.find_window.preview.scroll.0.borrow();
        let handle = &scroll.base_handle;
        let line = length(cx.global::<ThemeAdapter>().scales.typography.code_md.line);
        let page = (handle.bounds().size.height - line).max(line);
        let delta = match key {
            "up" => line,
            "down" => -line,
            "pageup" => page,
            "pagedown" => -page,
            _ => return,
        };
        let offset = handle.offset();
        handle.set_offset(point(
            offset.x,
            (offset.y + delta).clamp(-handle.max_offset().y, Pixels::ZERO),
        ));
        cx.notify();
    }

    pub(crate) fn find_preview_view(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Stateful<Div> {
        let s = &a.scales;
        let c = &a.theme.color;
        let preview = &self.find_window.preview;
        let focused = self.find_window_focused() && self.find_window.focus == Focus::Preview;
        let pane = div()
            .id("find-preview")
            .debug_selector(|| "find-preview".into())
            .flex_1()
            .min_w(length(s.space.step_0))
            .min_h(length(s.space.step_0))
            .overflow_hidden()
            .bg(color(c.surface_editor))
            .border_l(length(s.border.hairline))
            .border_color(color(if focused {
                c.focus_ring
            } else {
                c.border_subtle
            }))
            .when(preview.target.is_some(), |el| {
                el.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|view, _, window, cx| {
                        view.focus_find_window(Focus::Preview, window, cx);
                    }),
                )
            });
        let message = match &preview.source {
            None if preview.target.is_some() => "Loading preview…",
            None => "Select a match to preview its source",
            Some(Err(Unavailable::Changed)) => "The file changed — rerun the search",
            Some(Err(Unavailable::Unreadable)) => "Could not read the file",
            Some(Ok(source)) => {
                let list = uniform_list(
                    "find-preview-lines",
                    source.lines.len(),
                    cx.processor(|view, rows: Range<usize>, window, cx| {
                        let Some((session, key, file, current)) = view.find_preview_selection()
                        else {
                            return Vec::new();
                        };
                        let Some(Ok(source)) = view.find_window.preview.source.as_ref() else {
                            return Vec::new();
                        };
                        let a = cx.global::<ThemeAdapter>();
                        let code = &a.scales.typography.code_md;
                        let width = f32::from(view.tool_window_width(
                            ToolWindowId::Find,
                            window.viewport_size().width,
                            a,
                        )) - a.scales.metric.find_window_tree_width;
                        let number_columns = source.lines.end.ilog10() + 1;
                        let inset = 3. * a.scales.space.step_2 + number_columns as f32 * code.size;
                        let columns = ((width - inset) / code.size).max(1.) as usize;
                        let skip = if current.column >= columns {
                            current.column - columns / 3
                        } else {
                            0
                        };
                        let bytes = columns * char::MAX.len_utf8();
                        let target = view.find_window.preview.target.as_ref().unwrap();
                        let tab_width = target
                            .open
                            .and_then(|(id, _)| view.documents.get(id))
                            .map_or(view.settings.tab_size as usize, |doc| {
                                doc.indentation(&view.settings).tab_width
                            });
                        let style = RowStyle {
                            a,
                            line_height: length(code.line),
                            tab_width,
                            skip,
                            bytes,
                        };
                        #[cfg(test)]
                        view.find_window
                            .preview
                            .built_rows
                            .set(view.find_window.preview.built_rows.get() + rows.len());
                        rows.map(|row| {
                            preview_row(
                                source,
                                source.lines.start + row,
                                file,
                                current,
                                !session.excluded.contains(key),
                                target,
                                &style,
                            )
                        })
                        .collect()
                    }),
                )
                .size_full()
                .track_scroll(&preview.scroll);
                return pane.child(list);
            }
        };
        pane.child(
            div()
                .id("find-preview-message")
                .debug_selector(|| "find-preview-message".into())
                .px(length(s.space.step_2))
                .py(length(s.space.step_1))
                .text_color(color(c.text_muted))
                .text_size(length(s.typography.ui_sm.size))
                .child(message),
        )
    }
}

fn read_source(
    root: &Path,
    path: &Path,
    fingerprint: Option<FileFingerprint>,
    usage: bool,
) -> Result<Buffer, Unavailable> {
    let resolved = path.canonicalize().map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            Unavailable::Changed
        } else {
            Unavailable::Unreadable
        }
    })?;
    if if usage {
        resolved != path
    } else {
        !resolved.starts_with(root)
    } {
        return Err(Unavailable::Changed);
    }
    let bytes =
        tempest_project::read_bounded(&resolved, MAX_FILE_BYTES as u64).map_err(|error| {
            if error.kind() == std::io::ErrorKind::InvalidData {
                Unavailable::Changed
            } else {
                Unavailable::Unreadable
            }
        })?;
    if fingerprint.is_some_and(|expected| !expected.matches(&bytes)) {
        return Err(Unavailable::Changed);
    }
    Ok(Buffer::new(&String::from_utf8_lossy(&bytes)))
}

fn same_occurrence(buffer: &Buffer, occurrence: &Occurrence, target: &Target) -> bool {
    let start = occurrence.range.start;
    let end = start.saturating_add(occurrence.matched.len());
    if end != occurrence.range.end
        || buffer.byte_to_line(start) != occurrence.line
        || buffer.slice(occurrence.range.clone()).is_err()
    {
        return false;
    }
    if !buffer
        .slice(start..end)
        .is_ok_and(|text| text.to_string() == occurrence.matched.as_ref())
    {
        return false;
    }
    if target.usage || target.overlay.is_some() || target.fingerprint.is_some() {
        let Some(line) = buffer.line(occurrence.line) else {
            return false;
        };
        let mut hasher = DefaultHasher::new();
        hasher.write(line.to_string().trim().as_bytes());
        return hasher.finish() == occurrence.anchor.line_hash;
    }
    true
}

struct RowStyle<'a> {
    a: &'a ThemeAdapter,
    line_height: Pixels,
    tab_width: usize,
    skip: usize,
    bytes: usize,
}

fn preview_row(
    source: &Source,
    line: usize,
    file: &FileNode,
    current: &Occurrence,
    included: bool,
    target: &Target,
    style: &RowStyle<'_>,
) -> Stateful<Div> {
    let a = style.a;
    let s = &a.scales;
    let c = &a.theme.color;
    let line_start = source.buffer.line_to_byte(line);
    let line_end = source.buffer.line_to_byte(line + 1);
    let mut start = (line_start + style.skip).min(line_end);
    let mut end = (start + style.bytes).min(line_end);
    while !source.buffer.is_char_boundary(start) {
        start += 1;
    }
    while !source.buffer.is_char_boundary(end) {
        end -= 1;
    }
    let part = source
        .buffer
        .slice(start..end.max(start))
        .unwrap()
        .to_string();
    let part = part.strip_suffix('\n').unwrap_or(&part);
    let end = start + part.len();
    let (mut text, tabs) = expand_tabs(part, style.tab_width);
    let first = file
        .occurrences
        .partition_point(|hit| hit.range.end < start);
    let mut highlights: Vec<_> = file.occurrences[first..]
        .iter()
        .take_while(|hit| hit.range.start <= end)
        .filter_map(|hit| {
            let left = hit.range.start.max(start);
            let right = hit.range.end.min(end);
            if left > right || (left == right && !hit.range.is_empty()) {
                return None;
            }
            if !source.trusted_revision && !same_occurrence(&source.buffer, hit, target) {
                return None;
            }
            let range = display_byte(left - start, &tabs)..display_byte(right - start, &tabs);
            Some((range, hit.range == current.range))
        })
        .collect();
    let font = a.font(true, &s.typography.code_md, false);
    let run = TextRun {
        len: text.len(),
        font,
        color: color(c.text_primary),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let mut runs = vec![run.clone()];
    let change = (included && current.line == line)
        .then(|| current.replacement_label())
        .flatten()
        .and_then(|replacement| {
            let index = highlights.iter().position(|(_, current)| *current)?;
            let (old, _) = highlights.remove(index);
            let addition = format!(" {replacement}");
            let new = old.end..old.end + addition.len();
            for (range, _) in &mut highlights {
                if range.start >= old.end {
                    range.start += addition.len();
                    range.end += addition.len();
                }
            }
            text.insert_str(old.end, &addition);
            let mut removed = run.clone();
            removed.len = old.len();
            removed.strikethrough = Some(StrikethroughStyle {
                thickness: length(s.border.hairline),
                color: Some(run.color),
            });
            runs = vec![
                TextRun {
                    len: old.start,
                    ..run.clone()
                },
                removed,
                TextRun {
                    len: new.len(),
                    ..run.clone()
                },
                TextRun {
                    len: text.len() - new.end,
                    ..run
                },
            ];
            runs.retain(|run| run.len != 0);
            Some((old, new))
        });
    let code_size = length(s.typography.code_md.size);
    let height = style.line_height;
    let matched = color(c.editor_find_match);
    let selected = color(c.editor_find_match_current);
    let border = color(c.editor_find_match_current_border);
    let hairline = length(s.border.hairline);
    let removed = color(c.diff_removed_background);
    let added = color(c.diff_added_background);
    let replacement_shown = change.is_some();
    div()
        .id(("find-preview-line", line))
        .debug_selector(move || format!("find-preview-line-{line}"))
        .h(height)
        .w_full()
        .flex()
        .items_center()
        .gap(length(s.space.step_2))
        .px(length(s.space.step_2))
        .when(replacement_shown, |el| {
            el.debug_selector(|| "find-preview-change".into())
        })
        .child(
            div()
                .flex_shrink_0()
                .text_right()
                .text_color(color(c.editor_line_number))
                .font_family(a.code_family())
                .text_size(code_size)
                .child(format!(
                    "{:>width$}",
                    line + 1,
                    width = source.lines.end.to_string().len()
                )),
        )
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, cx| {
                    let shaped =
                        window
                            .text_system()
                            .shape_line(text.into(), code_size, &runs, None);
                    if let Some((old, new)) = change {
                        for (range, background) in [(old, removed), (new, added)] {
                            let left = shaped.x_for_index(range.start);
                            let right = shaped.x_for_index(range.end);
                            window.paint_quad(fill(
                                Bounds::new(
                                    point(bounds.origin.x + left, bounds.origin.y),
                                    size((right - left).max(hairline), height),
                                ),
                                background,
                            ));
                        }
                    }
                    for (range, current) in highlights {
                        let left = shaped.x_for_index(range.start);
                        let right = shaped.x_for_index(range.end);
                        let rect = Bounds::new(
                            point(bounds.origin.x + left.min(right), bounds.origin.y),
                            size((right - left).abs().max(hairline), height),
                        );
                        window.paint_quad(if current {
                            quad(
                                rect,
                                Pixels::ZERO,
                                selected,
                                hairline,
                                border,
                                BorderStyle::default(),
                            )
                        } else {
                            fill(rect, matched)
                        });
                    }
                    let _ = shaped.paint(bounds.origin, height, TextAlign::Left, None, window, cx);
                },
            )
            .flex_1()
            .min_w(length(s.space.step_0))
            .h_full(),
        )
}

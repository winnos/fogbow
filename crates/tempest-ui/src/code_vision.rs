use crate::{
    analysis::document_allows,
    foundation::Foundation,
    lsp::server_language,
    state::{
        analysis::Passive,
        code_vision::{self, Cache, Count, Declaration, Job, QueryKind, Queue, Stamp},
        documents::{Document, DocumentId},
        editor::expand_tabs,
        editor_groups::GroupId,
        lsp::{Answer, Command, Query},
    },
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{
    App, Bounds, ContentMask, Context, Entity, Pixels, Task, TextAlign, TextRun, Window, point,
};
use std::{
    collections::{BTreeMap, HashMap},
    ops::Range,
    time::Duration,
};
use tempest_project::DocumentKey;
use tempest_text::{AppliedTransaction, Buffer};

#[derive(Default)]
pub(crate) struct Host {
    disabled_for_driver: bool,
    connection: Option<(u64, u64)>,
    generation: u64,
    documents: HashMap<DocumentId, Lenses>,
    viewport: Option<Viewport>,
    timer: Option<(Delay, Task<()>)>,
    queue: Queue,
    requests: HashMap<Job, Task<()>>,
}

struct Lenses {
    key: DocumentKey,
    version: u64,
    outline_version: u64,
    lines: BTreeMap<usize, Vec<Declaration>>,
    cache: Cache,
}

#[derive(PartialEq, Eq)]
struct Viewport {
    document: DocumentId,
    group: GroupId,
    stamp: Stamp,
    ready: bool,
    rows: Range<usize>,
    lines: Vec<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Delay {
    Edit,
    Scroll,
}

impl Host {
    #[cfg(test)]
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    #[cfg(test)]
    pub(crate) fn pending(&self) -> bool {
        self.timer.is_some() || !self.requests.is_empty() || !self.queue.is_idle()
    }

    fn cancel_requests(&mut self) {
        self.requests.clear();
        self.queue.replace([]);
    }

    fn clear_viewport(&mut self) {
        self.timer = None;
        self.viewport = None;
        self.cancel_requests();
    }

    fn eligible(doc: &Document) -> bool {
        doc.buffer.is_some()
            && doc.valid_utf8
            && doc.mode.language_features_enabled()
            && server_language(doc).is_some()
            && document_allows(Passive::CodeVision, doc)
            && doc.key().is_some()
    }
}

impl Foundation {
    pub(crate) fn code_vision_needs_outline(&self) -> bool {
        self.code_vision_connection().is_some()
            && self.documents.active().is_some_and(Host::eligible)
    }

    pub fn disable_code_vision_for_driver(&mut self) {
        self.code_vision.disabled_for_driver = true;
    }

    pub(crate) fn invalidate_code_vision(&mut self, cx: &mut Context<Self>) {
        self.code_vision.generation = self.code_vision.generation.wrapping_add(1);
        self.code_vision.cancel_requests();
        cx.notify();
    }

    pub(crate) fn reset_code_vision(&mut self) {
        self.code_vision.clear_viewport();
        for (id, _) in self.code_vision.documents.drain() {
            if let Some(doc) = self.documents.get_mut(id) {
                set_lens_lines(doc, Vec::new());
            }
        }
    }

    fn code_vision_connection(&self) -> Option<(u64, u64)> {
        if self.code_vision.disabled_for_driver
            || !self.settings.code_vision_enabled
            || self.power_save()
            || self.lsp_shutdown_started
            || self.lsp_session.is_none()
        {
            return None;
        }
        let connection = self.lsp_status.connection.as_ref()?;
        (connection.capabilities.references && connection.capabilities.document_symbol)
            .then_some((self.lsp_epoch, connection.generation))
    }

    pub(crate) fn sync_code_vision(&mut self) {
        let connection = self.code_vision_connection();
        if self.code_vision.connection != connection {
            self.reset_code_vision();
            self.code_vision.connection = connection;
        }
        if connection.is_none() {
            return;
        }
        let active = self.documents.active;
        let mut tracked = std::mem::take(&mut self.code_vision.documents);
        tracked.retain(|id, lenses| {
            let keep = self
                .documents
                .get(*id)
                .is_some_and(|doc| Host::eligible(doc) && doc.key() == Some(&lenses.key));
            if !keep && let Some(doc) = self.documents.get_mut(*id) {
                set_lens_lines(doc, Vec::new());
            }
            keep
        });
        let new_active = active.filter(|id| !tracked.contains_key(id));
        for id in tracked
            .keys()
            .copied()
            .collect::<Vec<_>>()
            .into_iter()
            .chain(new_active)
        {
            let Some(doc) = self.documents.get(id).filter(|doc| Host::eligible(doc)) else {
                continue;
            };
            let key = doc.key().unwrap();
            let Some(outline) = self.outline_for(key) else {
                continue;
            };
            if tracked.get(&id).is_some_and(|lenses| {
                lenses.version == doc.version && lenses.outline_version == outline.version
            }) {
                continue;
            }
            let lines = code_vision::declarations(outline, doc.buffer.as_ref().unwrap());
            let mut cache = tracked
                .remove(&id)
                .map_or_else(Cache::default, |lenses| lenses.cache);
            if doc.version == outline.version {
                cache.retain(&lines);
            }
            let lenses = Lenses {
                key: key.clone(),
                version: doc.version,
                outline_version: outline.version,
                lines,
                cache,
            };
            let doc = self.documents.get_mut(id).unwrap();
            set_lens_lines(doc, lenses.lines.keys().copied().collect());
            tracked.insert(id, lenses);
        }
        self.code_vision.documents = tracked;
        if self.code_vision.viewport.as_ref().is_some_and(|viewport| {
            Some(viewport.document) != active
                || !self.code_vision.documents.contains_key(&viewport.document)
        }) {
            self.code_vision.clear_viewport();
        }
    }

    pub(crate) fn code_vision_viewport(
        &mut self,
        document: DocumentId,
        group: GroupId,
        rows: Range<usize>,
        lens_rows: &[(usize, usize)],
        cx: &mut Context<Self>,
    ) {
        if self.documents.groups.focused() != group || self.documents.active != Some(document) {
            return;
        }
        if self.composition().is_some() {
            if let Some(viewport) = &mut self.code_vision.viewport {
                viewport.ready = false;
            }
            self.code_vision.cancel_requests();
            return;
        }
        let Some(lenses) = self.code_vision.documents.get(&document) else {
            self.code_vision.clear_viewport();
            return;
        };
        let viewport = Viewport {
            document,
            group,
            stamp: Stamp {
                version: lenses.version,
                generation: self.code_vision.generation,
            },
            ready: lenses.version == lenses.outline_version
                && self.lsp_attached.get(&document) == Some(&lenses.key),
            rows,
            lines: lens_rows.iter().map(|&(_, line)| line).collect(),
        };
        let previous = self.code_vision.viewport.as_ref();
        if previous == Some(&viewport) {
            return;
        }
        let same_document = previous.is_some_and(|old| old.document == document);
        let edited = previous
            .is_some_and(|old| same_document && old.stamp.version != viewport.stamp.version);
        let scrolled = previous
            .is_some_and(|old| same_document && (old.group != group || old.rows != viewport.rows));
        self.code_vision.cancel_requests();
        self.code_vision.viewport = Some(viewport);
        if !same_document {
            self.code_vision.timer = None;
        }
        let motion = &cx.global::<ThemeAdapter>().scales.motion;
        let delay = if edited {
            Some((Delay::Edit, motion.code_vision_delay_ms))
        } else if scrolled && !matches!(self.code_vision.timer, Some((Delay::Edit, _))) {
            Some((Delay::Scroll, motion.code_vision_scroll_delay_ms))
        } else {
            None
        };
        if let Some((delay, ms)) = delay {
            let timer = cx
                .background_executor()
                .timer(Duration::from_secs_f64(f64::from(ms) / 1000.));
            self.code_vision.timer = Some((
                delay,
                cx.spawn(async move |this, cx| {
                    timer.await;
                    let _ = this.update(cx, |view, cx| {
                        view.code_vision.timer = None;
                        view.queue_code_vision(cx);
                    });
                }),
            ));
        } else if self.code_vision.timer.is_none() {
            self.queue_code_vision(cx);
        }
    }

    fn code_vision_target(&self) -> Option<(&Viewport, &Document)> {
        let viewport = self.code_vision.viewport.as_ref()?;
        let doc = self
            .documents
            .active()
            .filter(|doc| doc.id == viewport.document)?;
        let lenses = self.code_vision.documents.get(&doc.id)?;
        if !viewport.ready
            || viewport.group != self.documents.groups.focused()
            || viewport.stamp.version != doc.version
            || viewport.stamp.generation != self.code_vision.generation
            || self.code_vision_connection()? != self.code_vision.connection?
            || !Host::eligible(doc)
            || self.composition().is_some()
            || self.lsp_attached.get(&doc.id) != Some(&lenses.key)
            || doc.key() != Some(&lenses.key)
        {
            return None;
        }
        Some((viewport, doc))
    }

    fn queue_code_vision(&mut self, cx: &mut Context<Self>) {
        let Some((viewport, doc)) = self.code_vision_target() else {
            return;
        };
        let lenses = &self.code_vision.documents[&doc.id];
        let implementations = self.code_vision_implementations();
        let jobs: Vec<_> = viewport
            .lines
            .iter()
            .filter_map(|line| lenses.lines.get(line))
            .flatten()
            .flat_map(|declaration| declaration.jobs(implementations))
            .filter(|job| !lenses.cache.attempted(job, viewport.stamp))
            .collect();
        self.code_vision.queue.replace(jobs);
        self.dispatch_code_vision(cx);
    }

    fn dispatch_code_vision(&mut self, cx: &mut Context<Self>) {
        let Some((viewport, doc)) = self.code_vision_target() else {
            return;
        };
        let (document, stamp) = (doc.id, viewport.stamp);
        let key = doc.key().unwrap().clone();
        let generation = self.code_vision.connection.unwrap().1;
        let session = self.lsp_session.as_ref().unwrap();
        while let Some(job) = self.code_vision.queue.take() {
            let query = match job.kind {
                QueryKind::Usages => Query::References { byte: job.byte },
                QueryKind::Implementations => Query::Locations {
                    kind: tempest_lsp::locations::Kind::Implementation,
                    byte: job.byte,
                },
            };
            let (reply, incoming) = tokio::sync::oneshot::channel();
            session.send(Command::Request {
                key: Some(key.clone()),
                version: stamp.version,
                generation,
                query,
                reply,
            });
            let request = job.clone();
            let task = cx.spawn(async move |this, cx| {
                let answer = incoming.await.ok().and_then(Result::ok);
                let _ = this.update(cx, |view, cx| {
                    if view.code_vision.requests.remove(&request).is_none() {
                        return;
                    }
                    view.code_vision.queue.finish();
                    let Some((viewport, doc)) = view
                        .code_vision_target()
                        .filter(|(viewport, doc)| viewport.stamp == stamp && doc.id == document)
                    else {
                        return;
                    };
                    let count = match answer {
                        Some(Answer::References {
                            targets, capped, ..
                        }) => Some(Count {
                            total: targets.len(),
                            capped,
                        }),
                        Some(Answer::Locations(targets)) => {
                            let key = doc.key().unwrap();
                            let buffer = doc.buffer.as_ref().unwrap();
                            let total = targets
                                .into_iter()
                                .filter(|target| {
                                    if &target.key != key {
                                        return true;
                                    }
                                    let byte = target.encoding.byte(buffer, target.position);
                                    byte != request.byte && byte != request.start
                                })
                                .count();
                            Some(Count {
                                total,
                                capped: false,
                            })
                        }
                        _ => None,
                    };
                    let document = viewport.document;
                    view.code_vision
                        .documents
                        .get_mut(&document)
                        .unwrap()
                        .cache
                        .record(&request, stamp, count);
                    view.dispatch_code_vision(cx);
                    cx.notify();
                });
            });
            self.code_vision.requests.insert(job, task);
        }
    }

    fn code_vision_implementations(&self) -> bool {
        self.lsp_status
            .connection
            .as_ref()
            .is_some_and(|conn| conn.capabilities.implementation)
    }

    pub(crate) fn code_vision_settled(&self) -> bool {
        let Some((viewport, doc)) = self.code_vision_target() else {
            return false;
        };
        let lenses = &self.code_vision.documents[&doc.id];
        self.code_vision.timer.is_none()
            && self.code_vision.queue.is_idle()
            && !viewport.lines.is_empty()
            && viewport.lines.iter().all(|line| {
                lenses.lines.get(line).is_some_and(|decls| {
                    decls
                        .iter()
                        .flat_map(|decl| decl.jobs(self.code_vision_implementations()))
                        .all(|job| lenses.cache.count(&job, Some(viewport.stamp)).is_some())
                })
            })
    }

    pub(crate) fn code_vision_label(&self, document: DocumentId, line: usize) -> Option<String> {
        let lenses = self.code_vision.documents.get(&document)?;
        let on_line = lenses.lines.get(&line)?;
        let labels: Vec<_> = on_line
            .iter()
            .flat_map(|decl| decl.jobs(self.code_vision_implementations()))
            .filter_map(|job| lenses.cache.count(&job, None)?.label(job.kind))
            .collect();
        (!labels.is_empty()).then(|| labels.join("    "))
    }
}

fn set_lens_lines(doc: &mut Document, lines: Vec<usize>) {
    let groups: Vec<_> = doc.views.parked.iter().map(|(group, _)| *group).collect();
    for group in groups {
        doc.set_view_lens_lines(group, lines.clone());
    }
    doc.set_view_lens_lines(doc.views.live, lines);
}

pub(crate) struct Paint<'a> {
    pub(crate) document: DocumentId,
    pub(crate) buffer: &'a Buffer,
    pub(crate) preview: Option<&'a AppliedTransaction>,
    pub(crate) rows: &'a [(usize, usize)],
    pub(crate) content: Bounds<Pixels>,
    pub(crate) scroll_x: f32,
    pub(crate) scroll_y: f32,
    pub(crate) line_height: f32,
    pub(crate) tab_width: usize,
}

impl Paint<'_> {
    pub(crate) fn draw(
        &self,
        view: &Entity<Foundation>,
        a: &ThemeAdapter,
        window: &mut Window,
        cx: &mut App,
    ) {
        let ink = color(a.theme.color.editor_inlay_hint);
        let style = &a.scales.typography.code_sm;
        let zoom = crate::editor::fold_zoom(a);
        let view = view.read(cx);
        let labels: Vec<_> = self
            .rows
            .iter()
            .filter_map(|&(display, line)| {
                let source = self.preview.map_or(line, |record| {
                    record.edits.iter().rev().fold(line, |row, edit| {
                        if row >= edit.new_end_position.row {
                            row - edit.new_end_position.row + edit.old_end_position.row
                        } else {
                            row
                        }
                    })
                });
                Some((
                    display,
                    line,
                    view.code_vision_label(self.document, source)?,
                ))
            })
            .collect();
        if labels.is_empty() {
            return;
        }
        let cell = crate::editor::code_vision_cell(a, window);
        window.with_content_mask(
            Some(ContentMask {
                bounds: self.content,
            }),
            |window| {
                for (display, line, label) in labels {
                    let Some(line) = self.buffer.line(line) else {
                        continue;
                    };
                    let indent: String = line
                        .chunks()
                        .flat_map(str::chars)
                        .take_while(|ch| matches!(ch, ' ' | '\t'))
                        .collect();
                    let (indent, _) = expand_tabs(&indent, self.tab_width);
                    let len = label.len();
                    #[cfg(test)]
                    crate::code_vision_tests::observe_paint(display, &label);
                    let label = window.text_system().shape_line(
                        label.into(),
                        length(style.size * zoom),
                        &[TextRun {
                            len,
                            font: a.font(true, style, false),
                            color: ink,
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        }],
                        None,
                    );
                    let origin = self.content.origin
                        + point(
                            length(indent.len() as f32 * cell - self.scroll_x),
                            length(display as f32 * self.line_height - self.scroll_y),
                        );
                    label
                        .paint(
                            origin,
                            length(self.line_height),
                            TextAlign::Left,
                            None,
                            window,
                            cx,
                        )
                        .expect("code vision glyph paint");
                }
            },
        );
    }
}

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
    App, Bounds, ContentMask, Context, CursorStyle, Entity, Hitbox, HitboxBehavior, Pixels, Point,
    ShapedLine, Task, TextAlign, TextRun, Window, point, size,
};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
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
    edit_generation: u64,
    documents: HashMap<DocumentId, Lenses>,
    versions: HashMap<DocumentId, (u64, bool)>,
    viewports: BTreeMap<GroupId, Viewport>,
    next_viewports: BTreeMap<GroupId, Viewport>,
    flush_queued: bool,
    timer: Option<(Delay, Task<()>)>,
    queue: Queue<Request>,
    requests: HashMap<Request, Task<()>>,
    pub(crate) scene_hit: Option<Hit>,
    pub(crate) scene_query: Option<QueryKind>,
    pub(crate) perf_document: Option<DocumentId>,
    perf_recorded: bool,
}

struct Lenses {
    key: DocumentKey,
    version: u64,
    outline_version: u64,
    lines: BTreeMap<usize, Vec<Declaration>>,
    cache: Cache,
}

impl Lenses {
    fn pending_jobs(
        &self,
        lines: impl IntoIterator<Item = usize>,
        stamp: Stamp,
        implementations: bool,
    ) -> Vec<Job> {
        lines
            .into_iter()
            .filter_map(|line| self.lines.get(&line))
            .flatten()
            .flat_map(|declaration| declaration.jobs(implementations))
            .filter(|job| !self.cache.attempted(job, stamp))
            .collect()
    }
}

#[derive(PartialEq, Eq)]
struct Viewport {
    document: DocumentId,
    stamp: Stamp,
    edit_generation: u64,
    ready: bool,
    rows: Range<usize>,
    lines: Vec<usize>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Request {
    document: DocumentId,
    stamp: Stamp,
    job: Job,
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

    pub(crate) fn tracks(&self, document: DocumentId) -> bool {
        self.documents.contains_key(&document)
    }

    fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.cancel_requests();
    }

    fn cancel_requests(&mut self) {
        self.requests.clear();
        self.queue.replace([]);
    }

    fn clear_viewport(&mut self) {
        self.timer = None;
        self.viewports.clear();
        self.next_viewports.clear();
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
    pub(crate) fn code_vision_needs_outline(&self, doc: &Document) -> bool {
        self.code_vision_connection().is_some() && Host::eligible(doc)
    }

    pub(crate) fn code_vision_visible_documents(&self) -> Vec<DocumentId> {
        if self.visible_dock_maximized() || self.code_vision_connection().is_none() {
            return Vec::new();
        }
        let mut seen = HashSet::new();
        self.documents
            .groups
            .order()
            .into_iter()
            .filter_map(|group| self.documents.groups.group(group)?.active)
            .filter(|document| seen.insert(*document))
            .collect()
    }

    pub(crate) fn watch_code_vision(&self, cx: &mut Context<Self>) {
        let project = self.project.as_ref().unwrap();
        cx.subscribe(
            project,
            |this, project, _: &crate::tree::ProjectFilesChanged, cx| {
                if this.project.as_ref() == Some(&project) {
                    this.invalidate_code_vision(cx);
                }
            },
        )
        .detach();
        cx.subscribe(
            project,
            |this, project, _: &crate::tree::ProjectRescan, cx| {
                if this.project.as_ref() == Some(&project) {
                    this.invalidate_code_vision(cx);
                }
            },
        )
        .detach();
    }

    pub fn disable_code_vision_for_driver(&mut self) {
        self.code_vision.disabled_for_driver = true;
    }

    pub(crate) fn invalidate_code_vision(&mut self, cx: &mut Context<Self>) {
        self.code_vision.invalidate();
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

    pub(crate) fn sync_code_vision(&mut self, cx: &mut Context<Self>) {
        if self.code_vision.perf_document.is_some() {
            return;
        }
        let connection = self.code_vision_connection();
        if self.code_vision.connection != connection {
            self.reset_code_vision();
            self.code_vision.connection = connection;
        }
        let versions = &mut self.code_vision.versions;
        // References can change when any open buffer changes, even in a hidden tab.
        let mut edited = false;
        for doc in &self.documents.tabs {
            let (previous, _) = versions
                .insert(doc.id, (doc.version, doc.dirty))
                .unwrap_or_default();
            edited |= previous != doc.version;
        }
        let mut discarded = false;
        if versions.len() != self.documents.tabs.len() {
            versions.retain(|id, (_, dirty)| {
                let open = self.documents.get(*id).is_some();
                discarded |= !open && *dirty;
                open
            });
        }
        if edited || discarded {
            self.code_vision.invalidate();
        }
        if edited {
            self.code_vision.edit_generation = self.code_vision.generation;
        }
        if connection.is_none() {
            return;
        }
        let visible = self.code_vision_visible_documents();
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
        let new_visible: Vec<_> = visible
            .into_iter()
            .filter(|id| !tracked.contains_key(id))
            .collect();
        for id in tracked
            .keys()
            .copied()
            .collect::<Vec<_>>()
            .into_iter()
            .chain(new_visible)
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
        if self
            .code_vision
            .viewports
            .iter()
            .any(|(&group, viewport)| !self.code_vision_shows(group, viewport.document))
        {
            self.flush_code_vision_on_defer(cx);
        }
    }

    fn code_vision_shows(&self, group: GroupId, document: DocumentId) -> bool {
        !self.visible_dock_maximized()
            && self
                .documents
                .groups
                .group(group)
                .and_then(|group| group.active)
                == Some(document)
            && self.code_vision.tracks(document)
    }

    pub(crate) fn code_vision_viewport(
        &mut self,
        document: DocumentId,
        group: GroupId,
        rows: Range<usize>,
        lines: Vec<usize>,
        cx: &mut Context<Self>,
    ) {
        if self.code_vision.perf_document == Some(document) {
            if self.documents.groups.focused() == group {
                self.record_code_vision_scheduler(document, &lines);
            }
            return;
        }
        let Some(lenses) = self.code_vision.documents.get(&document) else {
            return;
        };
        let viewport = Viewport {
            document,
            stamp: Stamp {
                version: lenses.version,
                generation: self.code_vision.generation,
            },
            edit_generation: self.code_vision.edit_generation,
            ready: lenses.version == lenses.outline_version
                && self.lsp_attached.get(&document) == Some(&lenses.key)
                && self.composition().is_none(),
            rows,
            lines,
        };
        if self.code_vision.viewports.get(&group) != Some(&viewport) {
            self.code_vision.next_viewports.insert(group, viewport);
            self.flush_code_vision_on_defer(cx);
        }
    }

    fn flush_code_vision_on_defer(&mut self, cx: &mut Context<Self>) {
        if self.code_vision.flush_queued {
            return;
        }
        // Collect every pane's prepaint before changing the window-wide request queue.
        self.code_vision.flush_queued = true;
        let owner = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = owner.update(cx, |view, cx| view.flush_code_vision_viewports(cx));
        });
    }

    fn flush_code_vision_viewports(&mut self, cx: &mut Context<Self>) {
        self.code_vision.flush_queued = false;
        let next = std::mem::take(&mut self.code_vision.next_viewports);
        let mut current = std::mem::take(&mut self.code_vision.viewports);
        let before = current.len();
        current.retain(|&group, viewport| self.code_vision_shows(group, viewport.document));
        let mut changed = before != current.len();
        let (mut edited, mut scrolled) = (false, false);
        for (group, viewport) in next {
            if !self.code_vision_shows(group, viewport.document) {
                continue;
            }
            if let Some(old) = current.insert(group, viewport) {
                let new = &current[&group];
                if old == *new {
                    continue;
                }
                if old.document == new.document {
                    edited |= old.stamp.version != new.stamp.version
                        || old.edit_generation != new.edit_generation;
                    scrolled |= old.rows != new.rows;
                }
            }
            changed = true;
        }
        self.code_vision.viewports = current;
        if !changed {
            return;
        }
        self.code_vision.cancel_requests();
        if self.code_vision.viewports.is_empty() {
            self.code_vision.timer = None;
            return;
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

    fn code_vision_target(&self, document: DocumentId, stamp: Stamp) -> Option<&Document> {
        let doc = self.documents.get(document)?;
        let lenses = self.code_vision.documents.get(&document)?;
        if stamp.version != doc.version
            || stamp.generation != self.code_vision.generation
            || self.code_vision_connection()? != self.code_vision.connection?
            || !Host::eligible(doc)
            || self.composition().is_some()
            || self.lsp_attached.get(&document) != Some(&lenses.key)
            || doc.key() != Some(&lenses.key)
            || !self.code_vision.viewports.iter().any(|(&group, viewport)| {
                viewport.ready
                    && viewport.document == document
                    && viewport.stamp == stamp
                    && self.code_vision_shows(group, document)
            })
        {
            return None;
        }
        Some(doc)
    }

    fn queue_code_vision(&mut self, cx: &mut Context<Self>) {
        let mut seen = HashSet::new();
        let mut jobs = Vec::new();
        for viewport in self
            .code_vision
            .viewports
            .values()
            .filter(|viewport| viewport.ready)
        {
            let document = viewport.document;
            let stamp = viewport.stamp;
            if self.code_vision_target(document, stamp).is_none() {
                continue;
            }
            let lenses = &self.code_vision.documents[&document];
            let lines = viewport
                .lines
                .iter()
                .copied()
                .filter(|line| seen.insert((document, *line)));
            jobs.extend(
                lenses
                    .pending_jobs(lines, stamp, self.code_vision_implementations())
                    .into_iter()
                    .map(|job| Request {
                        document,
                        stamp,
                        job,
                    }),
            );
        }
        self.code_vision.queue.replace(jobs);
        self.dispatch_code_vision(cx);
    }

    fn dispatch_code_vision(&mut self, cx: &mut Context<Self>) {
        while let Some(request) = self.code_vision.queue.take() {
            let Request {
                document,
                stamp,
                job,
            } = &request;
            let Some(doc) = self.code_vision_target(*document, *stamp) else {
                self.code_vision.queue.finish();
                continue;
            };
            let query = match job.kind {
                QueryKind::Usages => Query::References { byte: job.byte },
                QueryKind::Implementations => Query::Locations {
                    kind: tempest_lsp::locations::Kind::Implementation,
                    byte: job.byte,
                },
            };
            let (reply, incoming) = tokio::sync::oneshot::channel();
            self.lsp_session.as_ref().unwrap().send(Command::Request {
                key: doc.key().cloned(),
                version: stamp.version,
                generation: self.code_vision.connection.unwrap().1,
                query,
                reply,
            });
            let pending = request.clone();
            let task = cx.spawn(async move |this, cx| {
                let answer = incoming.await.ok().and_then(Result::ok);
                let _ = this.update(cx, |view, cx| {
                    if view.code_vision.requests.remove(&pending).is_none() {
                        return;
                    }
                    view.code_vision.queue.finish();
                    let Request {
                        document,
                        stamp,
                        job,
                    } = pending;
                    if let Some(doc) = view.code_vision_target(document, stamp) {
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
                                let total = crate::state::symbols::distinct_targets(targets)
                                    .into_iter()
                                    .filter(|target| {
                                        if &target.key != key {
                                            return true;
                                        }
                                        let byte = target.encoding.byte(buffer, target.position);
                                        byte != job.byte && byte != job.start
                                    })
                                    .count();
                                Some(Count {
                                    total,
                                    capped: false,
                                })
                            }
                            _ => None,
                        };
                        view.code_vision
                            .documents
                            .get_mut(&document)
                            .unwrap()
                            .cache
                            .record(&job, stamp, count);
                        cx.notify();
                    }
                    view.dispatch_code_vision(cx);
                });
            });
            self.code_vision.requests.insert(request, task);
        }
    }

    fn code_vision_implementations(&self) -> bool {
        self.lsp_status
            .connection
            .as_ref()
            .is_some_and(|conn| conn.capabilities.implementation)
    }

    pub(crate) fn code_vision_settled(&self) -> bool {
        let Some(viewport) = self
            .code_vision
            .viewports
            .get(&self.documents.groups.focused())
        else {
            return false;
        };
        let Some(doc) = self.code_vision_target(viewport.document, viewport.stamp) else {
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
        let labels: Vec<_> = self
            .code_vision_labels(document, line)?
            .map(|(_, label)| label)
            .collect();
        (!labels.is_empty()).then(|| labels.join("    "))
    }

    fn code_vision_labels(
        &self,
        document: DocumentId,
        line: usize,
    ) -> Option<impl Iterator<Item = (Job, String)> + '_> {
        let lenses = self.code_vision.documents.get(&document)?;
        Some(
            lenses
                .lines
                .get(&line)?
                .iter()
                .flat_map(|decl| decl.jobs(self.code_vision_implementations()))
                .filter_map(|job| {
                    let label = lenses.cache.count(&job, None)?.label(job.kind)?;
                    Some((job, label))
                }),
        )
    }

    pub(crate) fn open_code_vision(
        &mut self,
        hit: &Hit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.action_context().dialog_open
            || self.menu.is_some()
            || self.popup.is_some()
            || self.composition().is_some()
            || self.code_vision_connection().is_none()
        {
            return;
        }
        self.focus_editor_group(hit.group, window, cx);
        self.flush_pending_command(cx);
        let current = self.documents.active().is_some_and(|doc| {
            doc.id == hit.document
                && doc.version == hit.version
                && Host::eligible(doc)
                && self.lsp_attached.get(&doc.id) == doc.key()
                && self
                    .code_vision
                    .documents
                    .get(&doc.id)
                    .is_some_and(|lenses| {
                        lenses.outline_version == doc.version && lenses.version == doc.version
                    })
        });
        if !current || self.documents.groups.focused() != hit.group {
            return;
        }
        self.focus_editor(window, cx);
        match hit.job.kind {
            QueryKind::Usages => {
                let bounds = hit.hitbox.bounds;
                let anchor = crate::state::tooltip::Rect {
                    x: bounds.origin.x.into(),
                    y: bounds.origin.y.into(),
                    width: bounds.size.width.into(),
                    height: bounds.size.height.into(),
                };
                self.open_usages_popup_at(hit.job.byte, Some(anchor), window, cx);
            }
            QueryKind::Implementations => {
                self.go_to_locations_at(
                    tempest_lsp::locations::Kind::Implementation,
                    Some((hit.job.byte, hit.job.start)),
                    cx,
                );
            }
        }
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
    pub(crate) group: GroupId,
    pub(crate) version: u64,
    pub(crate) buffer: &'a Buffer,
    pub(crate) preview: Option<&'a AppliedTransaction>,
    pub(crate) rows: &'a [(usize, usize)],
    pub(crate) content: Bounds<Pixels>,
    pub(crate) sticky_height: Pixels,
    pub(crate) scroll_x: f32,
    pub(crate) scroll_y: f32,
    pub(crate) line_height: f32,
    pub(crate) tab_width: usize,
}

#[derive(Clone)]
pub(crate) struct Hit {
    pub(crate) hitbox: Hitbox,
    document: DocumentId,
    group: GroupId,
    version: u64,
    job: Job,
}

impl Hit {
    pub(crate) fn declaration_start(&self) -> usize {
        self.job.start
    }

    pub(crate) fn kind(&self) -> QueryKind {
        self.job.kind
    }
}

#[derive(Default)]
pub(crate) struct Frame {
    rows: Vec<(Point<Pixels>, ShapedLine)>,
    pub(crate) hits: Vec<Hit>,
}

impl Paint<'_> {
    pub(crate) fn visible_lines(&self) -> Vec<usize> {
        if self.preview.is_some() || self.content.size.height <= self.sticky_height {
            return Vec::new();
        }
        self.rows
            .iter()
            .filter_map(|&(display, line)| {
                let top = length(display as f32 * self.line_height) - length(self.scroll_y);
                (top < self.content.size.height
                    && top + length(self.line_height) > self.sticky_height)
                    .then_some(line)
            })
            .collect()
    }

    pub(crate) fn layout(
        &self,
        view: &Entity<Foundation>,
        a: &ThemeAdapter,
        window: &mut Window,
        cx: &App,
    ) -> Frame {
        let view = view.read(cx);
        let a = a.for_view_mode(view.view_mode.mode());
        let ink = color(a.theme.color.editor_inlay_hint);
        let style = &a.scales.typography.code_sm;
        let zoom = crate::editor::fold_zoom(a);
        let interactive = self.preview.is_none()
            && (view.code_vision.perf_document == Some(self.document)
                || view.code_vision_connection().is_some())
            && view
                .code_vision
                .documents
                .get(&self.document)
                .is_some_and(|lenses| {
                    lenses.outline_version == self.version && lenses.version == self.version
                });
        let mut frame = Frame::default();
        let clip = Bounds::from_corners(
            point(
                self.content.origin.x,
                self.content.origin.y + self.sticky_height,
            ),
            self.content.bottom_right(),
        );
        let cell = crate::editor::code_vision_cell(a, window);
        for &(display, line) in self.rows {
            let source = self.preview.map_or(line, |record| {
                record.edits.iter().rev().fold(line, |row, edit| {
                    if row >= edit.new_end_position.row {
                        row - edit.new_end_position.row + edit.old_end_position.row
                    } else {
                        row
                    }
                })
            });
            let Some(labels) = view.code_vision_labels(self.document, source) else {
                continue;
            };
            let mut text = String::new();
            let mut targets = Vec::new();
            for (job, label) in labels {
                if !text.is_empty() {
                    text.push_str("    ");
                }
                let start = text.len();
                text.push_str(&label);
                if interactive {
                    targets.push((job, start..text.len()));
                }
            }
            if text.is_empty() {
                continue;
            }
            let Some(line) = self.buffer.line(line) else {
                continue;
            };
            let indent: String = line
                .chunks()
                .flat_map(str::chars)
                .take_while(|ch| matches!(ch, ' ' | '\t'))
                .collect();
            let (indent, _) = expand_tabs(&indent, self.tab_width);
            let len = text.len();
            let label = window.text_system().shape_line(
                text.into(),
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
            let position = point(
                length(indent.len() as f32 * cell),
                length(display as f32 * self.line_height),
            );
            let origin = self.content.origin + position
                - point(length(self.scroll_x), length(self.scroll_y));
            for (job, range) in targets {
                let left = label.x_for_index(range.start);
                let right = label.x_for_index(range.end);
                let bounds = Bounds::new(
                    origin + point(left, Pixels::ZERO),
                    size(right - left, length(self.line_height)),
                )
                .intersect(&clip);
                if bounds.size.width > Pixels::ZERO && bounds.size.height > Pixels::ZERO {
                    let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
                    frame.hits.push(Hit {
                        hitbox,
                        document: self.document,
                        group: self.group,
                        version: self.version,
                        job,
                    });
                }
            }
            frame.rows.push((position, label));
        }
        frame
    }
}

impl Frame {
    pub(crate) fn draw(
        &self,
        content: Bounds<Pixels>,
        scroll: Point<Pixels>,
        line_height: f32,
        window: &mut Window,
        cx: &mut App,
    ) {
        if self.rows.is_empty() {
            return;
        }
        window.with_content_mask(Some(ContentMask { bounds: content }), |window| {
            for (position, label) in &self.rows {
                #[cfg(test)]
                crate::code_vision_tests::observe_paint(
                    (f32::from(position.y) / line_height).round() as usize,
                    &label.text,
                );
                label
                    .paint(
                        content.origin + *position - scroll,
                        length(line_height),
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    )
                    .expect("code vision glyph paint");
            }
        });
        for hit in &self.hits {
            window.set_cursor_style(CursorStyle::PointingHand, &hit.hitbox);
        }
    }
}

impl Foundation {
    pub fn begin_perf_code_vision(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        use crate::state::{
            lsp::SymbolNode,
            measurement::CodeVisionReadings,
            outline::{Outline, OutlineData},
        };

        let id = self
            .documents
            .active
            .ok_or("expected the Code Vision fixture")?;
        let doc = self.documents.get_mut(id).unwrap();
        let buffer = doc.buffer.as_ref().ok_or("expected the loaded fixture")?;
        if buffer.line_count() != CodeVisionReadings::SOURCE_LINES {
            return Err("expected the 5000-line Code Vision fixture");
        }
        let nodes = (0..buffer.line_count())
            .filter_map(|line| {
                let text = buffer.line(line)?.to_string();
                let name = text.strip_prefix("export function ")?.split_once('(')?.0;
                let start = buffer.line_to_byte(line);
                let byte = start + "export function ".len();
                Some(SymbolNode {
                    name: name.into(),
                    kind: 12,
                    depth: 0,
                    range: start..start + text.len(),
                    selection: byte..byte + name.len(),
                    detail: None,
                    deprecated: false,
                })
            })
            .collect();
        let outline = Outline {
            version: doc.version,
            generation: 0,
            data: std::sync::Arc::new(OutlineData::new(nodes, false)),
            shifts: Vec::new(),
        };
        let lines = code_vision::declarations(&outline, buffer);
        let mut cache = Cache::default();
        let stamp = Stamp {
            version: doc.version,
            generation: 0,
        };
        for job in lines.values().flatten().flat_map(|decl| decl.jobs(false)) {
            cache.record(
                &job,
                stamp,
                Some(Count {
                    total: 2,
                    capped: false,
                }),
            );
        }
        self.code_vision.documents.insert(
            id,
            Lenses {
                key: doc.key().ok_or("expected a saved fixture")?.clone(),
                version: doc.version,
                outline_version: doc.version,
                lines,
                cache,
            },
        );
        self.code_vision.perf_document = Some(id);
        crate::measurement::record(|m| m.code_vision = Some(CodeVisionReadings::default()))
            .ok_or("measurement disabled")?;
        self.set_perf_editor_wrap(false, cx);
        self.focus_editor(window, cx);
        self.set_perf_code_vision_phase(true, cx);
        Ok(())
    }

    pub fn set_perf_code_vision_phase(&mut self, on: bool, cx: &mut Context<Self>) {
        let id = self.code_vision.perf_document.unwrap();
        let doc = self.documents.get_mut(id).unwrap();
        let lines = if on {
            self.code_vision.documents[&id]
                .lines
                .keys()
                .copied()
                .collect()
        } else {
            Vec::new()
        };
        set_lens_lines(doc, lines);
        doc.viewport.borrow_mut().restore_top = false;
        let lens_rows = doc.folds.map().lens_lines().count();
        crate::measurement::record(|m| m.code_vision.as_mut().unwrap().start_phase(on, lens_rows));
        self.scroll_editor(0., 0., cx);
    }

    pub fn scroll_perf_code_vision(&mut self, step: usize, cx: &mut Context<Self>) {
        let doc = self.documents.active().unwrap();
        let map = doc.folds.map();
        let line = step * 16;
        let display = map.to_display(line);
        let display = display - usize::from(display > 0 && map.text_line(display - 1).is_none());
        let line_height = cx.global::<ThemeAdapter>().scales.typography.code_md.line;
        self.scroll_editor_by_axis(display as f32 * line_height, false, cx);
    }

    pub fn finish_perf_code_vision(&self) -> Result<(), &'static str> {
        crate::measurement::record(|m| m.code_vision.as_mut().unwrap().finish())
            .ok_or("measurement disabled")?
    }

    fn record_code_vision_scheduler(&mut self, document: DocumentId, rows: &[usize]) {
        if self.code_vision.perf_recorded || rows.is_empty() {
            return;
        }
        let lenses = &self.code_vision.documents[&document];
        // A new generation measures a cold viewport without disturbing the counts used for paint.
        let cold = Stamp {
            version: lenses.version,
            generation: 1,
        };
        let mut queue = Queue::default();
        queue.replace(lenses.pending_jobs(rows.iter().copied(), cold, false));
        let mut requests = 0;
        while queue.take().is_some() {
            requests += 1;
            queue.finish();
        }
        crate::measurement::record(|m| {
            m.code_vision.as_mut().unwrap().requests_per_screen = Some(requests)
        });
        self.code_vision.perf_recorded = true;
    }
}

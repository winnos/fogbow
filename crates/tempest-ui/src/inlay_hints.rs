use crate::{
    actions,
    analysis::document_allows,
    foundation::Foundation,
    lsp::server_language,
    measurement,
    state::{
        actions::{ActionContext, ActionId},
        analysis::Passive,
        documents::{Document, DocumentId},
        editor::visible_lines,
        inlay_hints::{Snapshot, preferences, request_window, request_windows},
        lsp::{Answer, Command, InlayHint, Query},
        measurement::{InlayReadings, InlayViewport, measure_inlay_labels, take_inlay_labels},
        requests::{Anchor, Current, Slot},
        web_lsp::primary,
    },
    theme_adapter::ThemeAdapter,
    web_completion::Target,
};
use gpui::{Context, Div, Stateful, Task, Window as EditorWindow, prelude::*};
use std::{collections::HashMap, ops::Range, time::Duration};
use tempest_lsp::{
    inlay_hints::{Kind, Preferences},
    lifecycle::{ServerId, State},
};
use tempest_project::DocumentKey;
use tempest_text::{AppliedTransaction, Buffer};

#[derive(Default)]
pub(crate) struct Host {
    typescript_connection: Option<Origin>,
    configured: Preferences,
    documents: HashMap<DocumentId, Pending>,
    // The file and language each tab's published hints were answered for.
    hinted: HashMap<DocumentId, (DocumentKey, &'static str)>,
    session_disabled: bool,
    perf_document: Option<DocumentId>,
    // The preferences of the previous pass, to drop a kind once it turns off.
    wanted: Preferences,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Origin {
    server: ServerId,
    generation: u64,
}

impl Origin {
    fn current(self, doc: &Document) -> Current {
        Current {
            session: self.server.0,
            generation: Some(self.generation),
            document: Some(doc.id),
            version: doc.version,
            anchor: Anchor::None,
        }
    }
}

struct Pending {
    origin: Origin,
    key: DocumentKey,
    slot: Slot,
    version: Option<u64>,
    window: Option<Window>,
    // Keep the individual runs so opening a fold exposes uncovered rows.
    requested: Option<(u64, Vec<Range<usize>>)>,
    timer: Option<(Delay, Task<()>)>,
    request: Option<Task<()>>,
    failures: u32,
}

impl Pending {
    fn new(origin: Origin, key: DocumentKey) -> Self {
        Self {
            origin,
            key,
            slot: Slot::default(),
            version: None,
            window: None,
            requested: None,
            timer: None,
            request: None,
            failures: 0,
        }
    }

    fn matches(&self, origin: Origin, target: &Target<'_>) -> bool {
        self.origin == origin && target.key == Some(&self.key)
    }
}

#[derive(Clone, Eq, PartialEq)]
struct Window {
    visible: Range<usize>,
    ranges: Vec<Range<usize>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Delay {
    Edit,
    Scroll,
    Retry,
}

const RETRY_MS: u64 = 1_000;
const RETRY_LIMIT_MS: u64 = 30_000;

impl Foundation {
    pub(crate) fn inlay_snapshot(
        &self,
        doc: &Document,
        preview: Option<&AppliedTransaction>,
    ) -> Snapshot {
        let snapshot = doc
            .inlay_hints
            .snapshot()
            .with_swatches(&doc.syntax.swatches.snapshot);
        let snapshot = if self.npm_document_path(doc).is_some() {
            snapshot.with_npm(doc.npm_inlays.snapshot())
        } else {
            snapshot
        };
        match preview {
            Some(record) => snapshot.composed(record),
            None => snapshot,
        }
    }

    /// Keep existing scene and performance workloads independent of live hints.
    pub fn disable_inlay_hints_for_driver(&mut self) {
        self.inlay.session_disabled = true;
    }

    pub fn inlay_hints_settled(&self) -> bool {
        self.inlay
            .documents
            .values()
            .all(|pending| pending.timer.is_none() && pending.request.is_none())
    }

    #[cfg(test)]
    pub(crate) fn inlay_request_in_flight(&self) -> bool {
        self.documents
            .active
            .and_then(|id| self.inlay.documents.get(&id))
            .is_some_and(|pending| pending.request.is_some())
    }

    pub(crate) fn sync_inlay_hints(&mut self, _: &mut Context<Self>) {
        if self.inlay.perf_document.is_some() {
            return;
        }
        let wanted = self.inlay_preferences();
        if self.inlay.wanted != wanted {
            for doc in self
                .documents
                .tabs
                .iter_mut()
                .filter(|doc| server_language(doc).is_some())
            {
                doc.inlay_hints.remove_disabled(&self.inlay.wanted, &wanted);
            }
            self.inlay.wanted = wanted.clone();
        }
        let connection = self.inlay_typescript_connection();
        if self.inlay.typescript_connection != connection {
            self.inlay.typescript_connection = connection;
            // The handshake sends the full configuration with every kind off.
            self.inlay.configured = Preferences::default();
        }
        if connection.is_some()
            && self.inlay.configured != wanted
            && let Some(session) = &self.lsp_session
        {
            session.send(Command::Configure(wanted.clone()));
            self.inlay.configured = wanted.clone();
            self.inlay
                .documents
                .retain(|_, pending| Some(pending.origin) != connection);
        }
        if !self.inlay_enabled() || self.lsp_shutdown_started {
            self.inlay.documents.clear();
            self.inlay.hinted.clear();
            for doc in &mut self.documents.tabs {
                doc.inlay_hints.clear();
            }
            return;
        }
        let mut documents = std::mem::take(&mut self.inlay.documents);
        documents.retain(|&id, pending| {
            self.inlay_current(id)
                .is_some_and(|(origin, picked)| pending.matches(origin, &picked))
        });
        self.inlay.documents = documents;
        let typescript_disabled = wanted == Preferences::default()
            || matches!(
                self.lsp_status.state,
                Some(State::Stopped(_) | State::NotFound(_))
            );
        // Retargeting keeps the tab's document, so drop what the old file answered.
        for (id, (key, language)) in std::mem::take(&mut self.inlay.hinted) {
            let Some(doc) = self.documents.get(id) else {
                continue;
            };
            let unavailable = match self.web_action_server_kind(id) {
                Some(kind) => matches!(
                    self.web_server_state(kind),
                    Some(State::Stopped(_) | State::NotFound(_))
                ),
                None => typescript_disabled,
            };
            if doc.key() == Some(&key)
                && self.inlay_language(doc) == Some(language)
                && document_allows(Passive::InlayHints, doc)
                && !unavailable
            {
                self.inlay.hinted.insert(id, (key, language));
            } else {
                self.documents.get_mut(id).unwrap().inlay_hints.clear();
                self.inlay.documents.remove(&id);
            }
        }
    }

    pub(crate) fn inlay_viewport(
        &mut self,
        document: DocumentId,
        rows: Option<(usize, usize)>,
        cx: &mut Context<Self>,
    ) {
        self.record_perf_swatch_viewport(document, rows);
        if self.inlay.perf_document == Some(document) {
            self.perf_inlay_layout(document, rows, cx);
            return;
        }
        if self.composition().is_some() || self.documents.active != Some(document) {
            return;
        }
        let Some((origin, _)) = self.inlay_current(document) else {
            return;
        };
        let Some((first, last)) = rows else { return };
        let doc = self.documents.get(document).unwrap();
        let Some(buffer) = &doc.buffer else { return };
        let folds = doc.folds.map();
        let visible = folds.to_display(first)..folds.to_display(last) + 1;
        let pending = self
            .inlay
            .documents
            .entry(document)
            .or_insert_with(|| Pending::new(origin, doc.key().unwrap().clone()));
        let edited = pending
            .version
            .replace(doc.version)
            .is_some_and(|old| old != doc.version);
        if !edited
            && pending.requested.as_ref().is_some_and(|(version, ranges)| {
                *version == doc.version
                    && folds.runs(visible.clone()).all(|run| {
                        let start = buffer.line_to_byte(run.start);
                        let end = buffer.line_to_byte(run.end);
                        ranges
                            .iter()
                            .any(|range| range.start <= start && end <= range.end)
                    })
            })
        {
            pending.timer = None;
            return;
        }
        let ranges = request_windows(buffer, folds, visible.clone());
        let window = Window { visible, ranges };
        let window_changed = pending.window.as_ref() != Some(&window);
        pending.window = Some(window);
        // Scrolling updates the target of a queued edit without moving its deadline.
        if !edited
            && pending
                .timer
                .as_ref()
                .is_some_and(|(delay, _)| *delay != Delay::Scroll || !window_changed)
        {
            return;
        }
        let delay = if edited
            || pending
                .requested
                .as_ref()
                .is_some_and(|(version, _)| *version != doc.version)
        {
            Delay::Edit
        } else if pending.requested.is_some() {
            Delay::Scroll
        } else {
            self.start_inlay_request(document, cx);
            return;
        };
        let motion = &cx.global::<ThemeAdapter>().scales.motion;
        let ms = match delay {
            Delay::Edit => motion.inlay_hint_delay_ms,
            Delay::Scroll | Delay::Retry => motion.inlay_hint_scroll_delay_ms,
        };
        Self::schedule_inlay_request(
            pending,
            delay,
            Duration::from_secs_f64(f64::from(ms) / 1000.),
            document,
            cx,
        );
    }

    fn schedule_inlay_request(
        pending: &mut Pending,
        delay: Delay,
        after: Duration,
        document: DocumentId,
        cx: &mut Context<Self>,
    ) {
        let timer = cx.background_executor().timer(after);
        pending.timer = Some((
            delay,
            cx.spawn(async move |this, cx| {
                timer.await;
                let _ = this.update(cx, |this, cx| this.start_inlay_request(document, cx));
            }),
        ));
    }

    fn inlay_typescript_connection(&self) -> Option<Origin> {
        let connection = self.lsp_status.connection.as_ref()?;
        connection.capabilities.inlay_hint.then_some(Origin {
            server: self.lsp_status.server?,
            generation: connection.generation,
        })
    }

    fn inlay_enabled(&self) -> bool {
        self.settings.inlay_enabled && !self.inlay.session_disabled
    }

    fn inlay_preferences(&self) -> Preferences {
        preferences(&self.settings, !self.inlay.session_disabled).unwrap_or_default()
    }

    fn inlay_language(&self, doc: &Document) -> Option<&'static str> {
        server_language(doc).or_else(|| {
            self.web_action_server_kind(doc.id)?;
            primary(&doc.path).map(|(_, language)| language)
        })
    }

    fn inlay_current(&self, document: DocumentId) -> Option<(Origin, Target<'_>)> {
        let doc = self.documents.get(document)?;
        if self.lsp_shutdown_started
            || !self.inlay_enabled()
            || !self.analysis_allows(Passive::InlayHints, doc)
        {
            return None;
        }
        let picked = self.language_action_target(document)?;
        if !picked.connection.capabilities.inlay_hint {
            return None;
        }
        let origin = match picked.origin {
            Some((server, generation)) => Origin { server, generation },
            None if self.inlay_preferences() != Preferences::default() => {
                self.inlay_typescript_connection()?
            }
            None => return None,
        };
        Some((origin, picked))
    }

    fn start_inlay_request(&mut self, document: DocumentId, cx: &mut Context<Self>) {
        let current = self
            .inlay_current(document)
            .filter(|_| self.documents.active == Some(document) && self.composition().is_none())
            .and_then(|(origin, picked)| {
                let pending = self.inlay.documents.get(&document)?;
                pending
                    .matches(origin, &picked)
                    .then(|| origin.current(self.documents.get(document).unwrap()))
            });
        let Some(pending) = self.inlay.documents.get_mut(&document) else {
            return;
        };
        pending.timer = None;
        let Some(current) = current.filter(|current| Some(current.version) == pending.version)
        else {
            return;
        };
        let key = pending.key.clone();
        let Some(window) = pending.window.clone() else {
            return;
        };
        let folds = self.documents.get(document).unwrap().folds.map().clone();
        let ticket = pending.slot.begin(&current);
        pending.requested = Some((current.version, window.ranges.clone()));
        // Replacing the task closes its reply receiver and cancels the old RPC.
        pending.request = Some(cx.spawn(async move |this, cx| {
            let mut hints = Vec::new();
            let mut complete = true;
            for range in &window.ranges {
                let reply = this
                    .update(cx, |this, _| {
                        let (origin, picked) = this.inlay_current(document)?;
                        let current = origin.current(this.documents.get(document)?);
                        let pending = this.inlay.documents.get(&document)?;
                        if !pending.slot.accepts(&ticket, &current)
                            || this.composition().is_some()
                            || picked.key != Some(&key)
                        {
                            return None;
                        }
                        Some(picked.send(
                            ticket.version,
                            Query::InlayHints {
                                range: range.clone(),
                            },
                        ))
                    })
                    .ok()
                    .flatten();
                let Some(reply) = reply else {
                    complete = false;
                    break;
                };
                match reply.await {
                    Ok(Ok(Answer::InlayHints(run))) => hints.extend(run),
                    _ => {
                        complete = false;
                        break;
                    }
                }
            }
            let _ = this.update(cx, |this, cx| {
                let current = this.inlay_current(document).and_then(|(origin, picked)| {
                    (picked.key == Some(&key))
                        .then(|| origin.current(this.documents.get(document).unwrap()))
                });
                let composing = this.composition().is_some();
                let Some(pending) = this.inlay.documents.get_mut(&document) else {
                    return;
                };
                let Some(current) =
                    current.filter(|current| pending.slot.accepts_origin(&ticket, current))
                else {
                    return;
                };
                pending.request = None;
                if composing {
                    pending.requested = None;
                }
                if composing || !pending.slot.accepts(&ticket, &current) {
                    return;
                }
                if !complete {
                    // Nothing was published, so the window is not covered; retry it later.
                    pending.requested = None;
                    let backoff = RETRY_MS.saturating_mul(1 << pending.failures.min(5));
                    pending.failures += 1;
                    Self::schedule_inlay_request(
                        pending,
                        Delay::Retry,
                        Duration::from_millis(backoff.min(RETRY_LIMIT_MS)),
                        document,
                        cx,
                    );
                    return;
                }
                pending.failures = 0;
                let Some((first, last)) = window.ranges.first().zip(window.ranges.last()) else {
                    return;
                };
                let Some(language) = this
                    .documents
                    .get(document)
                    .and_then(|doc| this.inlay_language(doc))
                else {
                    return;
                };
                let doc = this.documents.get_mut(document).unwrap();
                let Some(buffer) = &doc.buffer else { return };
                this.inlay.hinted.insert(document, (key, language));
                let before = doc.inlay_hints.snapshot();
                doc.inlay_hints.replace_visible(
                    buffer,
                    &folds,
                    window.visible,
                    first.start..last.end,
                    hints,
                );
                if !same_hints(&before, &doc.inlay_hints.snapshot()) {
                    cx.notify();
                }
            });
        }));
    }
}

fn same_hints(before: &Snapshot, after: &Snapshot) -> bool {
    let before = before.on_row(0..=usize::MAX);
    let after = after.on_row(0..=usize::MAX);
    before.len() == after.len()
        && before.iter().zip(after).all(|(a, b)| {
            a.byte == b.byte
                && a.label == b.label
                && a.kind == b.kind
                && a.bias == b.bias
                && a.pad_left == b.pad_left
                && a.pad_right == b.pad_right
        })
}

impl Foundation {
    pub(crate) fn toggle_inlay_hints(&mut self, cx: &mut Context<Self>) {
        self.inlay.session_disabled = !self.inlay.session_disabled;
        cx.notify();
    }

    pub(crate) fn inlay_refresh_requested(&mut self, generation: u64, cx: &mut Context<Self>) {
        if let Some(server) = self.lsp_status.server {
            self.inlay_refresh_for_server(server, generation, cx);
        }
    }

    pub(crate) fn inlay_refresh_for_server(
        &mut self,
        server: ServerId,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        let origin = Origin { server, generation };
        let active = self.documents.active;
        self.inlay
            .documents
            .retain(|id, pending| pending.origin != origin || Some(*id) == active);
        let Some(document) = active.filter(|&id| {
            self.inlay_current(id)
                .is_some_and(|(current, _)| current == origin)
        }) else {
            return;
        };
        let Some(pending) = self
            .inlay
            .documents
            .get_mut(&document)
            .filter(|pending| pending.origin == origin)
        else {
            return;
        };
        if matches!(pending.timer, Some((Delay::Edit, _))) {
            return;
        }
        pending.slot.cancel();
        pending.request = None;
        pending.requested = None;
        self.start_inlay_request(document, cx);
    }
}

pub(crate) fn register(
    element: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    element.when(
        ActionId::ToggleInlayHints.spec().enabled(context, true),
        |el| {
            el.on_action(cx.listener(|this, _: &actions::ToggleInlayHints, _, cx| {
                if ActionId::ToggleInlayHints
                    .spec()
                    .enabled(&this.action_context(), true)
                {
                    this.toggle_inlay_hints(cx);
                }
            }))
        },
    )
}

const PERF_CALL_START: &str = "consume(";
const PERF_CALL: &str = "consume(123);";
const PERF_INLAY_LINES: usize = 20_000;

impl Foundation {
    pub fn begin_perf_inlay(
        &mut self,
        window: &mut EditorWindow,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        let mut text = format!("{PERF_CALL}\n").repeat(PERF_INLAY_LINES);
        text.pop();
        let request = self
            .documents
            .request_open("perf-inlay.ts".into(), None)
            .ok_or("a new in-memory inlay hint tab")?;
        self.documents.get_mut(request.id).unwrap().buffer = Some(Buffer::new(&text));
        measurement::record(|m| m.inlay = Some(InlayReadings::new(request.id)))
            .ok_or("measurement enabled for inlay hints")?;
        self.inlay.perf_document = Some(request.id);
        self.inlay.session_disabled = false;
        measure_inlay_labels(true);
        self.focus_editor(window, cx);
        cx.notify();
        Ok(())
    }

    pub fn scroll_perf_inlay(&mut self, cx: &mut Context<Self>) {
        let Some(doc) = self
            .inlay
            .perf_document
            .and_then(|id| self.documents.get_mut(id))
        else {
            return;
        };
        let buffer = doc.buffer.as_ref().unwrap();
        let line_height = cx.global::<ThemeAdapter>().scales.typography.code_md.line;
        let (y, rows) = {
            let v = doc.viewport.borrow();
            let y = (v.y + 8. * line_height).min((v.content_height - v.height).max(0.));
            (
                y,
                visible_lines(y, v.height, line_height, buffer.line_count()),
            )
        };
        if let Some(last) = rows.end.checked_sub(1) {
            // Ask the seeded source for the destination window before drawing it.
            seed_perf_inlay(doc, rows.start, last);
        }
        measurement::record(|m| {
            if let Some(run) = &mut m.inlay {
                run.scrolling = true;
            }
        });
        self.scroll_editor_by_axis(y, false, cx);
    }

    pub fn prepare_perf_inlay_typing(
        &mut self,
        window: &mut EditorWindow,
        cx: &mut Context<Self>,
    ) -> Option<()> {
        let id = self.inlay.perf_document?;
        let doc = self.documents.get(id)?;
        let row = doc.viewport.borrow().visible.start + 1;
        let pin = doc.buffer.as_ref()?.line_to_byte(row) + PERF_CALL_START.len();
        self.place_navigation(id, pin, cx);
        self.focus_editor(window, cx);
        Some(())
    }

    pub fn type_perf_inlay(&self) -> Option<()> {
        let doc = self.documents.active()?;
        if self.inlay.perf_document != Some(doc.id) {
            return None;
        }
        let at = measurement::now();
        measurement::record(|m| {
            m.inlay.as_mut()?.request_key(doc.version + 1, at);
            Some(())
        })
        .flatten()
    }

    pub fn finish_perf_inlay(&self) -> Result<(), &'static str> {
        measure_inlay_labels(false);
        measurement::record(|m| m.inlay.as_mut().ok_or("inlay workload missing")?.finish())
            .ok_or("measurement enabled for inlay hints")?
    }

    fn perf_inlay_layout(
        &mut self,
        document: DocumentId,
        rows: Option<(usize, usize)>,
        cx: &mut Context<Self>,
    ) {
        let shaped_labels = take_inlay_labels();
        let Some((first, last)) = rows else { return };
        let doc = self.documents.get_mut(document).unwrap();
        let buffer = doc.buffer.as_ref().unwrap();
        let start = buffer.line_to_byte(first);
        let end = buffer.line_to_byte(last + 1);
        // Read the snapshot that prepaint used, before seeding a different window.
        let visible_hints = doc.viewport.borrow().inlays.on_row(start..=end).len();
        measurement::record(|m| {
            if let Some(run) = &mut m.inlay {
                run.layout(InlayViewport {
                    first_row: first,
                    rows: last - first + 1,
                    visible_hints,
                    shaped_labels,
                });
            }
        });
        if seed_perf_inlay(doc, first, last) {
            cx.notify();
        }
    }
}

fn seed_perf_inlay(doc: &mut Document, first: usize, last: usize) -> bool {
    let buffer = doc.buffer.as_ref().unwrap();
    let visible = buffer.line_to_byte(first)..buffer.line_to_byte(last + 1);
    if doc
        .inlay_hints
        .covered()
        .is_some_and(|window| window.start <= visible.start && visible.end <= window.end)
    {
        return false;
    }
    let window = request_window(buffer, first..=last);
    let end = if window.end == buffer.len_bytes() {
        buffer.line_count()
    } else {
        buffer.byte_to_line(window.end)
    };
    let hints = (buffer.byte_to_line(window.start)..end)
        .flat_map(|row| {
            let start = buffer.line_to_byte(row);
            let line_end =
                buffer.line_to_byte(row + 1) - usize::from(row + 1 < buffer.line_count());
            [
                InlayHint {
                    byte: start + PERF_CALL_START.len(),
                    label: "value:".into(),
                    kind: Kind::Parameter,
                    padding_left: false,
                    padding_right: true,
                },
                InlayHint {
                    byte: line_end - 1,
                    label: ": number".into(),
                    kind: Kind::Type,
                    padding_left: true,
                    padding_right: false,
                },
            ]
        })
        .collect();
    doc.inlay_hints.replace(window, hints);
    true
}

#[cfg(test)]
mod perf_tests {
    use super::*;
    use crate::{input::tests::setup, measurement::tests::SessionGuard};
    use gpui::{TestAppContext, VisualTestContext};

    fn submit(visual: &mut VisualTestContext, started: f64) {
        visual.update(|window, app| {
            window.refresh();
            window.draw(app).clear(app);
        });
        measurement::record(|m| m.submitted(started, measurement::now(), None, None));
    }

    #[gpui::test]
    fn in_memory_workload_shapes_visible_hints_and_shifts_them_on_keys(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, b"");
        let _session = SessionGuard::new();
        visual.update(|window, app| {
            owner.update(app, |view, cx| view.begin_perf_inlay(window, cx).unwrap());
        });
        submit(&mut visual, measurement::now());
        submit(&mut visual, measurement::now());
        assert!(measurement::record(|m| m.inlay.as_ref().unwrap().ready()).unwrap());
        assert_eq!(
            owner.read_with(&visual, |view, _| {
                let doc = view.documents.active().unwrap();
                (
                    doc.key().is_none(),
                    doc.buffer.as_ref().unwrap().line_count(),
                )
            }),
            (true, PERF_INLAY_LINES)
        );

        for _ in 0..10 {
            owner.update(&mut visual, |view, cx| view.scroll_perf_inlay(cx));
            submit(&mut visual, measurement::now());
        }
        visual.update(|window, app| {
            owner.update(app, |view, cx| {
                view.prepare_perf_inlay_typing(window, cx).unwrap()
            });
        });
        let type_anchor = |visual: &VisualTestContext| {
            owner.read_with(visual, |view, _| {
                let doc = view.documents.active().unwrap();
                let buffer = doc.buffer.as_ref().unwrap();
                let row = buffer.byte_to_line(doc.selections.selections[0].head);
                let hints = doc.inlay_hints.snapshot();
                let hints = hints.on_row(buffer.line_to_byte(row)..=buffer.line_to_byte(row + 1));
                assert_eq!(hints.len(), 2);
                assert_eq!(hints[0].kind, Kind::Parameter);
                assert_eq!(hints[1].kind, Kind::Type);
                hints[1].byte
            })
        };
        let original = type_anchor(&visual);
        for (key, delta) in [("9", 1), ("backspace", 0)] {
            owner.read_with(&visual, |view, _| view.type_perf_inlay().unwrap());
            visual.simulate_keystrokes(key);
            submit(&mut visual, measurement::now());
            assert_eq!(type_anchor(&visual), original + delta);
        }

        measure_inlay_labels(false);
        measurement::record(|m| {
            let run = m.inlay.as_ref().unwrap();
            assert_eq!(run.scroll.len(), 10);
            assert_eq!(run.keystrokes.len(), 2);
            for sample in run.scroll.iter().chain(&run.keystrokes) {
                assert!(sample.visible_hints > 0);
                assert_eq!(sample.shaped_labels, sample.visible_hints);
            }
        });
    }
}

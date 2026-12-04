//! Paste from History uses the workbench picker and its platform text input.

use std::{
    collections::HashMap,
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use gpui::{prelude::*, *};
use tempest_text::Buffer;
use unicode_segmentation::UnicodeSegmentation;

use crate::{
    actions, clipboard_history, code_preview,
    foundation::Foundation,
    state::{
        actions::{ActionContext, ActionId},
        clipboard_history::{Entry, Model, join, join_preview},
        documents::DocumentId,
        paste_history::{Picks, SearchEntry, matching_cancellable, matching_warm},
    },
    theme_adapter::{ThemeAdapter, color, length, shadow},
};

pub(crate) fn register(
    el: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    el.when(
        ActionId::PasteFromHistory.spec().enabled(context, true),
        |el| {
            el.on_action(
                cx.listener(|this, _: &actions::PasteFromHistory, window, cx| {
                    this.open_paste_history(window, cx);
                }),
            )
        },
    )
}

pub(crate) struct Session {
    origin: DocumentId,
    _history_subscription: Subscription,
    window: AnyWindowHandle,
    generation: u64,
    query: Option<String>,
    request: Arc<AtomicU64>,
    filtering: bool,
    filtering_new_query: bool,
    accept_when_filtered: Option<DeferredAccept>,
    entries: Arc<[Arc<SearchEntry>]>,
    pub(crate) shown: Vec<u64>,
    rows: HashMap<u64, Row>,
    pub(crate) picks: Picks,
    pub(crate) preview: Buffer,
}

struct DeferredAccept {
    ids: Vec<u64>,
    use_filtered_picks: bool,
}

struct Row {
    label: SharedString,
    lines: usize,
}

impl Session {
    fn refresh_entries(&mut self, model: &Model) -> bool {
        if model
            .entries()
            .map(|entry| entry.id)
            .eq(self.entries.iter().map(|entry| entry.id))
        {
            return false;
        }

        let previous: HashMap<_, _> = self.entries.iter().map(|entry| (entry.id, entry)).collect();
        let (entries, rows) = model
            .entries()
            .map(|entry| {
                let search = previous.get(&entry.id).map_or_else(
                    || Arc::new(SearchEntry::new(entry.id, Arc::clone(&entry.text))),
                    |search| Arc::clone(search),
                );
                let row = self.rows.remove(&entry.id).unwrap_or_else(|| Row {
                    label: entry.preview.clone().into(),
                    lines: entry.lines,
                });
                (search, (entry.id, row))
            })
            .unzip::<_, _, Vec<_>, _>();
        self.entries = entries.into();
        self.rows = rows;
        self.shown.retain(|id| self.rows.contains_key(id));
        self.picks.retain(&self.shown);
        true
    }

    fn show(&mut self, mut shown: Vec<u64>) {
        shown.retain(|id| self.rows.contains_key(id));
        self.shown = shown;
        self.picks.retain(&self.shown);
        if self.picks.is_empty()
            && let Some(&id) = self.shown.first()
        {
            self.picks.select(0, id);
        }
    }

    fn with_picked<R>(
        &self,
        cx: &App,
        deferred: Option<&DeferredAccept>,
        build: impl FnOnce(&[&Entry]) -> R,
    ) -> Option<R> {
        if deferred.is_none() && self.picks.is_empty() {
            return None;
        }
        clipboard_history::read(cx, |model| {
            let history: HashMap<_, _> = model
                .entries()
                .filter(|entry| deferred.is_some() || self.picks.contains(entry.id))
                .map(|entry| (entry.id, entry))
                .collect();
            if deferred.is_some_and(|accept| accept.ids.iter().any(|id| !history.contains_key(id)))
            {
                return None;
            }
            let lookup = |id| history.get(&id).copied();
            // When the query itself was edited, the visible rows still belong
            // to the previous query. Use the new results once they are ready.
            let entries: Option<Vec<_>> = match deferred {
                Some(accept) if !accept.use_filtered_picks => accept
                    .ids
                    .iter()
                    .map(|id| lookup(*id).filter(|_| self.shown.contains(id)))
                    .collect(),
                _ => self.picks.picked(&self.shown).map(lookup).collect(),
            };
            entries
                .filter(|entries| !entries.is_empty())
                .map(|entries| build(&entries))
        })
        .flatten()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.request.fetch_add(1, Ordering::Relaxed);
    }
}

fn preview_lines(a: &ThemeAdapter) -> usize {
    (a.scales.metric.paste_history_preview_lines as usize).max(1)
}

impl Foundation {
    pub(crate) fn paste_history(&self) -> Option<&Session> {
        self.popup.as_ref()?;
        self.paste_history
            .as_ref()
            .filter(|session| session.generation == self.popup_generation)
    }

    pub(crate) fn open_paste_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !ActionId::PasteFromHistory
            .spec()
            .enabled(&self.action_context(), true)
        {
            return;
        }
        let Some(origin) = self.documents.active else {
            return;
        };
        self.flush_pending_command(cx);
        clipboard_history::sync(cx);
        self.begin_popup(true, window, cx);
        let max = cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize;
        self.popup = Some(crate::popup::Session::empty(max));
        self.paste_history = Some(Session {
            origin,
            _history_subscription: cx
                .observe_global::<clipboard_history::History>(Self::refresh_paste_history),
            window: window.window_handle(),
            generation: self.popup_generation,
            query: None,
            request: Arc::default(),
            filtering: false,
            filtering_new_query: false,
            accept_when_filtered: None,
            entries: Arc::default(),
            shown: Vec::new(),
            rows: HashMap::new(),
            picks: Picks::default(),
            preview: Buffer::new(""),
        });
        self.refresh_paste_history(cx);
    }

    fn refresh_paste_history(&mut self, cx: &mut Context<Self>) {
        if self.paste_history().is_none() {
            return;
        }
        let session = self.paste_history.as_mut().unwrap();
        let changed =
            clipboard_history::read(cx, |model| session.refresh_entries(model)).unwrap_or_default();
        if changed || session.query.is_none() {
            self.filter_paste_history(changed, cx);
        }
    }

    pub(crate) fn sync_paste_history(&mut self, cx: &mut Context<Self>) {
        self.filter_paste_history(false, cx);
    }

    fn filter_paste_history(&mut self, history_changed: bool, cx: &mut Context<Self>) {
        let Some((session, input)) = self.paste_history.as_mut().zip(self.line_input.as_ref())
        else {
            return;
        };
        // LineInput::text() includes the mark. The buffer is the committed query.
        let query = input.buffer.serialize();
        let query_changed = session.query.as_ref() != Some(&query);
        if !query_changed && !history_changed {
            return;
        }
        let revision = session.request.fetch_add(1, Ordering::Relaxed) + 1;
        session.query = Some(query.clone());
        if query_changed {
            session.filtering_new_query = true;
            session.accept_when_filtered = None;
        }
        session.filtering = !query.is_empty() && !session.rows.is_empty();
        if !session.filtering {
            session.filtering_new_query = false;
            session.accept_when_filtered = None;
            session.show(session.entries.iter().map(|entry| entry.id).collect());
            self.update_paste_history_preview(cx);
            return;
        }
        if query_changed
            && !history_changed
            && input.composition().is_none()
            && let Some(shown) = matching_warm(&session.entries, &query)
        {
            session.filtering = false;
            session.filtering_new_query = false;
            session.show(shown);
            self.update_paste_history_preview(cx);
            return;
        }
        let entries = Arc::clone(&session.entries);
        let request = Arc::clone(&session.request);
        let generation = session.generation;
        let window = session.window;
        cx.spawn(async move |this, cx| {
            let matches = cx
                .background_executor()
                .spawn(async move {
                    matching_cancellable(&entries, &query, || {
                        request.load(Ordering::Relaxed) != revision
                    })
                    .map(|shown| (query, shown))
                })
                .await;
            if let Some((query, shown)) = matches {
                let _ = window.update(cx, |_, window, cx| {
                    let _ = this.update(cx, |this, cx| {
                        let Some(session) = this.paste_history.as_mut().filter(|session| {
                            session.generation == generation
                                && session.request.load(Ordering::Relaxed) == revision
                        }) else {
                            return;
                        };
                        if this
                            .line_input
                            .as_ref()
                            .is_none_or(|input| input.buffer.serialize() != query)
                        {
                            return;
                        }
                        session.filtering = false;
                        session.filtering_new_query = false;
                        session.show(shown);
                        let accept = session.accept_when_filtered.take();
                        this.update_paste_history_preview(cx);
                        if let Some(accept) = accept
                            && this.composition().is_none()
                        {
                            this.paste_history_picks(Some(&accept), window, cx);
                        }
                    });
                });
            }
        })
        .detach();
        if history_changed {
            self.update_paste_history_preview(cx);
        }
    }

    fn update_paste_history_preview(&mut self, cx: &mut Context<Self>) {
        let session = self.paste_history.as_mut().unwrap();
        let max = preview_lines(cx.global::<ThemeAdapter>());
        let preview = session.with_picked(cx, None, |entries| join_preview(entries, max));
        session.preview = Buffer::new(preview.as_deref().unwrap_or_default());
        if let Some(row) = session.picks.cursor() {
            self.popup
                .as_ref()
                .unwrap()
                .scroll
                .scroll_to_item(row, ScrollStrategy::Nearest);
        }
        cx.notify();
    }

    fn pick_paste_history_row(&mut self, row: usize, modifiers: Modifiers, cx: &mut Context<Self>) {
        let session = self.paste_history.as_mut().unwrap();
        let id = session.shown[row];
        session.filtering_new_query = false;
        if modifiers.shift {
            session.picks.extend(row, &session.shown);
        } else if modifiers.platform {
            session.picks.toggle(row, id);
        } else {
            session.picks.select(row, id);
        }
        self.update_paste_history_preview(cx);
    }

    fn delete_paste_history_picks(&mut self, cx: &mut Context<Self>) {
        self.sync_paste_history(cx);
        let session = self.paste_history.as_mut().unwrap();
        if session.filtering {
            return;
        }
        let ids: Vec<_> = session.picks.picked(&session.shown).collect();
        if ids.is_empty() {
            return;
        }
        let row = session.picks.cursor().unwrap_or_default();
        clipboard_history::remove(&ids, cx);
        for id in ids {
            session.rows.remove(&id);
        }
        session.entries = session
            .entries
            .iter()
            .filter(|entry| session.rows.contains_key(&entry.id))
            .cloned()
            .collect();
        session.shown.retain(|id| session.rows.contains_key(id));
        session.picks = Picks::default();
        if let Some(last) = session.shown.len().checked_sub(1) {
            let neighbour = row.min(last);
            session.picks.select(neighbour, session.shown[neighbour]);
        }
        self.update_paste_history_preview(cx);
    }

    fn accept_paste_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let session = self.paste_history.as_mut().unwrap();
        if session.filtering {
            session.accept_when_filtered = Some(DeferredAccept {
                ids: session.picks.picked(&session.shown).collect(),
                use_filtered_picks: session.filtering_new_query,
            });
            return;
        }
        self.paste_history_picks(None, window, cx);
    }

    fn paste_history_picks(
        &mut self,
        deferred: Option<&DeferredAccept>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let session = self.paste_history().unwrap();
        if self.documents.active != Some(session.origin) || !self.action_context().document_writable
        {
            self.close_popup(window, cx);
            return;
        }
        let Some((text, metadata)) = session.with_picked(cx, deferred, join) else {
            return;
        };
        let item = match metadata {
            Some(metadata) => ClipboardItem::new_string_with_metadata(text, metadata),
            None => ClipboardItem::new_string(text),
        };
        self.close_popup(window, cx);
        clipboard_history::write(item.clone(), cx);
        self.paste_item(item, cx);
        window.notify_text_input_changed(&self.focus_handle);
    }

    pub(crate) fn paste_history_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let input = self.line_input.as_ref().unwrap();
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        if input.composition().is_some() {
            match key {
                "enter" => self.commit_composition(),
                "escape" => self.clear_composition(),
                "tab" | "up" | "down" | "pageup" | "pagedown" => return true,
                "delete" | "backspace" if key == "delete" || !modifiers.modified() => {
                    self.delete_from_paste_history_mark(key == "delete", window, cx);
                    return true;
                }
                _ => return false,
            }
            self.reset_caret(cx);
            self.sync_paste_history(cx);
            window.notify_text_input_changed(&self.focus_handle);
            return true;
        }
        match key {
            "escape" => self.close_popup(window, cx),
            "enter" => {
                self.sync_paste_history(cx);
                self.accept_paste_history(window, cx);
            }
            "delete" => self.delete_paste_history_picks(cx),
            "backspace" if input.buffer.is_empty() => self.delete_paste_history_picks(cx),
            "up" | "down" | "pageup" | "pagedown" => {
                self.sync_paste_history(cx);
                let session = self.paste_history().unwrap();
                if let Some(last) = session.shown.len().checked_sub(1) {
                    let page = (cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as isize
                        - 1)
                    .max(1);
                    let step = match key {
                        "up" => -1,
                        "pageup" => -page,
                        "pagedown" => page,
                        _ => 1,
                    };
                    let row = session
                        .picks
                        .cursor()
                        .map_or(0, |row| row.saturating_add_signed(step).min(last));
                    self.pick_paste_history_row(
                        row,
                        Modifiers {
                            shift: modifiers.shift,
                            ..Default::default()
                        },
                        cx,
                    );
                }
            }
            _ => return false,
        }
        true
    }

    fn delete_from_paste_history_mark(
        &mut self,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mark = self.line_input.as_ref().unwrap().composition().unwrap();
        let mut range = mark.selected.clone();
        if range.is_empty() {
            if forward {
                let Some(next) = mark.text[range.end..].graphemes(true).next() else {
                    return;
                };
                range.end += next.len();
            } else {
                let Some((start, _)) = mark.text[..range.end].grapheme_indices(true).next_back()
                else {
                    return;
                };
                range.start = start;
            }
        }
        let caret = mark.text[..range.start].encode_utf16().count();
        let mut text = mark.text.clone();
        text.replace_range(range, "");
        if text.is_empty() {
            self.clear_composition();
            self.reset_caret(cx);
            window.notify_text_input_changed(&self.focus_handle);
        } else {
            self.replace_and_mark_text_in_range(None, &text, Some(caret..caret), window, cx);
        }
    }

    fn paste_history_row(&self, row: usize, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let session = self.paste_history().unwrap();
        let id = session.shown[row];
        let entry = &session.rows[&id];
        let generation = session.generation;
        let picked = session.picks.contains(id);
        let s = &a.scales;
        let c = &a.theme.color;
        div()
            .id(("paste-history-row", id))
            .debug_selector(move || format!("paste-history-row-{row}"))
            .h(length(s.metric.picker_row_height))
            .w_full()
            .px(length(s.metric.menu_row_padding_x))
            .rounded(length(s.radius.sm))
            .flex()
            .items_center()
            .gap(length(s.space.step_2))
            .when(picked, |el| el.bg(color(c.fill_selected)))
            .when(!picked, |el| el.hover(|el| el.bg(color(c.fill_hover))))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if this.paste_history().is_some_and(|session| {
                        session.generation == generation && session.shown.get(row) == Some(&id)
                    }) {
                        this.pick_paste_history_row(row, event.modifiers, cx);
                    }
                }),
            )
            .child(div().flex_1().truncate().child(entry.label.clone()))
            .when(entry.lines > 1, |el| {
                el.child(
                    div()
                        .debug_selector(move || format!("paste-history-line-count-{row}"))
                        .flex_shrink_0()
                        .text_color(color(c.text_muted))
                        .child(format!("{} lines", entry.lines)),
                )
            })
            .when(session.picks.cursor_needs_ring(row), |el| {
                el.relative().child(
                    div()
                        .absolute()
                        .inset(length(s.space.step_0))
                        .size_full()
                        .rounded(length(s.radius.sm))
                        .border(length(s.border.hairline))
                        .border_color(color(c.focus_ring)),
                )
            })
            .into_any_element()
    }

    fn paste_history_query(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Stateful<Div> {
        let s = &a.scales;
        div()
            .id("paste-history-filter")
            .debug_selector(|| "paste-history-filter".into())
            .relative()
            .h(length(s.metric.picker_input_height))
            .border_b(length(s.border.hairline))
            .border_color(color(a.theme.color.border_default))
            .overflow_hidden()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.query_pointer(
                        event.position,
                        event.modifiers.shift,
                        event.click_count,
                        window,
                        cx,
                    );
                    if let Some(popup) = &mut this.popup {
                        popup.query_dragging = true;
                    }
                }),
            )
            .child(self.line_input_element(cx))
    }

    fn paste_history_preview(
        &self,
        buffer: &Buffer,
        lines: usize,
        a: &ThemeAdapter,
    ) -> Stateful<Div> {
        let s = &a.scales;
        let style = code_preview::Style {
            a,
            line_height: length(s.typography.code_md.line),
            tab_width: self.settings.tab_size as usize,
            skip: 0,
            bytes: (s.metric.paste_history_width / s.typography.code_md.size) as usize
                * char::MAX.len_utf8(),
        };
        div()
            .id("paste-history-preview")
            .debug_selector(|| "paste-history-preview".into())
            .border_t(length(s.border.hairline))
            .border_color(color(a.theme.color.border_default))
            .px(length(s.metric.menu_inset))
            .overflow_hidden()
            .children((0..lines).map(|line| {
                code_preview::row(
                    ("paste-history-preview-line", line).into(),
                    format!("paste-history-preview-line-{line}"),
                    None,
                    code_preview::line(buffer, line, &style),
                    code_preview::Marks {
                        highlights: vec![],
                        runs: None,
                        change: None,
                    },
                    &style,
                )
            }))
    }

    pub(crate) fn render_paste_history(
        &self,
        popup: &crate::popup::Session,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let session = self.paste_history()?;
        let history_filter =
            crate::measurement::record(|m| m.edit_assist.as_ref()?.expected_history_match())
                .flatten()
                .filter(|&has_match| {
                    !session.filtering && self.perf_history_filter_ready(has_match)
                });
        let size = window.viewport_size();
        let s = &a.scales;
        let c = &a.theme.color;
        let ring = a.theme.shadow.popover.ring.width;
        let inset = length(s.metric.menu_inset - ring);
        let margin = length(s.space.step_2);
        let row_height = length(s.metric.picker_row_height);
        let input_height = length(s.metric.picker_input_height);
        let width =
            length(s.metric.paste_history_width).min((size.width - margin * 2.).max(Pixels::ZERO));
        let top = length((f32::from(size.height) * s.metric.picker_top_fraction).round());
        let available = size.height - top - input_height * 2. - inset * 2.;
        let line_height = length(s.typography.code_md.line);
        let lines = if session.preview.is_empty() {
            0
        } else {
            let fit = ((available - row_height) / line_height) as usize;
            session.preview.line_count().min(preview_lines(a)).min(fit)
        };
        let count = session.shown.len();
        let fit = ((available - line_height * lines as f32) / row_height) as usize;
        let rows = count
            .max(1)
            .min(fit.max(1))
            .min(s.metric.picker_max_rows as usize);
        let message = if session.filtering {
            "Filtering clipboard history…"
        } else if session.rows.is_empty() {
            "Clipboard history is empty"
        } else {
            "No matching entries"
        };
        let panel = div()
            .id("paste-history")
            .debug_selector(|| "paste-history".into())
            .absolute()
            .left((size.width - width) / 2.)
            .top(top)
            .w(width)
            .rounded(length(s.radius.md))
            .bg(color(c.surface_raised))
            .shadow(shadow(a.theme.shadow.popover))
            .border(length(ring))
            .border_color(color(a.theme.shadow.popover.ring.color))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .h(input_height)
                    .px(length(s.metric.menu_row_padding_x))
                    .flex()
                    .items_center()
                    .border_b(length(s.border.hairline))
                    .border_color(color(c.border_default))
                    .child("Paste from History"),
            )
            .child(self.paste_history_query(a, cx))
            .child(div().p(inset).map(|el| {
                if count == 0 {
                    el.child(
                        div()
                            .debug_selector(move || message.into())
                            .h(row_height)
                            .px(length(s.metric.menu_row_padding_x))
                            .flex()
                            .items_center()
                            .text_color(color(c.text_muted))
                            .child(message),
                    )
                } else {
                    el.child(
                        uniform_list(
                            "paste-history-list",
                            count,
                            cx.processor(|this, range: Range<usize>, _, cx| {
                                let a = cx.global::<ThemeAdapter>();
                                range
                                    .map(|row| this.paste_history_row(row, a, cx))
                                    .collect()
                            }),
                        )
                        .h(row_height * rows as f32)
                        .w_full()
                        .track_scroll(&popup.scroll),
                    )
                }
            }))
            .when(lines > 0, |el| {
                el.child(self.paste_history_preview(&session.preview, lines, a))
            })
            .children(history_filter.map(|has_match| {
                canvas(
                    |_, _, _| (),
                    move |_, _, _, _| {
                        let at = crate::measurement::now();
                        crate::measurement::record(|m| {
                            if let Some(readings) = &mut m.edit_assist {
                                readings.history_filter_painted(has_match, at);
                            }
                        });
                    },
                )
                .absolute()
                .size_full()
            }));
        Some(
            div()
                .id("paste-history-overlay")
                .absolute()
                .size_full()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.close_popup(window, cx);
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.close_popup(window, cx);
                    }),
                )
                .child(panel)
                .into_any_element(),
        )
    }
}

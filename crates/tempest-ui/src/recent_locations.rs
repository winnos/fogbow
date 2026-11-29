//! A picker over the workbench's in-memory navigation history.
use crate::{
    actions, code_preview,
    commit_panel::{self, Check},
    foundation::Foundation,
    popup::{QueryPaint, paint_query},
    state::{
        actions::{ActionContext, ActionId},
        fuzzy::{Match, RankedMatch},
        measurement::Target,
        navigation::{History, Location, Recent},
        popup::{Effect, Item},
        recent_locations::shown,
    },
    theme_adapter::{ThemeAdapter, color, length, shadow},
};
use gpui::{prelude::*, *};
use std::{cell::RefCell, collections::HashMap, ops::Range, path::Path, rc::Rc};
use tempest_text::Buffer;
use unicode_segmentation::UnicodeSegmentation;

pub(crate) fn register(
    el: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    el.when(
        ActionId::RecentLocations.spec().enabled(context, true),
        |el| {
            el.on_action(
                cx.listener(|this, _: &actions::RecentLocations, window, cx| {
                    this.open_recent_locations(window, cx);
                }),
            )
        },
    )
}

pub(crate) struct Session {
    pub entries: Vec<Entry>,
    pub changed_only: bool,
    applied_changed_only: Option<bool>,
    pub shown: Vec<usize>,
    generation: u64,
    load: Option<Task<()>>,
    pending_deletions: Rc<RefCell<HashMap<usize, Location>>>,
    perf_disk_count: Option<usize>,
}

pub(crate) struct Entry {
    // Stable within the snapshot, including while a snippet read is pending.
    pub index: usize,
    pub recent: Recent,
    pub path: String,
    pub crumb: String,
    pub snippet: Snippet,
}

#[derive(Clone)]
pub(crate) enum Snippet {
    Pending,
    Lines {
        buffer: Buffer,
        lines: Range<usize>,
        caret_line: usize,
        filter_text: String,
    },
    Missing,
    Unavailable,
}

impl Snippet {
    fn filter_text(&self) -> &str {
        match self {
            Self::Lines { filter_text, .. } => filter_text,
            _ => "",
        }
    }

    fn from_buffer(buffer: &Buffer, byte: usize, line_count: usize, bytes: usize) -> Self {
        let caret_line = buffer.byte_to_line(byte);
        let start = caret_line
            .saturating_sub((line_count - 1) / 2)
            .min(buffer.line_count().saturating_sub(line_count));
        let lines = start..(start + line_count).min(buffer.line_count());
        let mut filter_text = String::new();
        for line in lines.clone() {
            let start = buffer.line_to_byte(line);
            let mut end = start
                .saturating_add(bytes)
                .min(buffer.line_to_byte(line + 1));
            while !buffer.is_char_boundary(end) {
                end -= 1;
            }
            let prefix = buffer.slice(start..end).unwrap().to_string();
            let lowercase = prefix.strip_suffix('\n').unwrap_or(&prefix).to_lowercase();
            if line != lines.start {
                filter_text.push('\n');
            }
            let mut end = lowercase.len().min(bytes);
            while !lowercase.is_char_boundary(end) {
                end -= 1;
            }
            filter_text.push_str(&lowercase[..end]);
        }
        Self::Lines {
            buffer: buffer.snapshot(),
            lines,
            caret_line,
            filter_text,
        }
    }
}

fn snippet_line_count(a: &ThemeAdapter) -> usize {
    (a.scales.metric.recent_locations_snippet_lines as usize).max(1)
}

fn snippet_line_bytes(a: &ThemeAdapter) -> usize {
    (a.scales.metric.recent_locations_width / a.scales.typography.code_md.size) as usize
        * char::MAX.len_utf8()
}

fn row_height(a: &ThemeAdapter) -> Pixels {
    length(
        a.scales.metric.picker_row_height
            + a.scales.typography.code_md.line * snippet_line_count(a) as f32
            + a.scales.space.step_1,
    )
}

fn read_snippets(
    root: &Path,
    locations: Vec<(usize, Location)>,
    lines: usize,
    bytes: usize,
) -> Vec<(usize, Snippet)> {
    let mut sources = HashMap::new();
    locations
        .into_iter()
        .map(|(index, location)| {
            let path = location.key.path();
            let source = sources.entry(location.key.clone()).or_insert_with(|| {
                crate::find_preview::read_source(root, path, None, true).map_err(|_| {
                    if matches!(path.try_exists(), Ok(false)) {
                        Snippet::Missing
                    } else {
                        Snippet::Unavailable
                    }
                })
            });
            let snippet = match source {
                Ok(buffer) => Snippet::from_buffer(buffer, location.byte, lines, bytes),
                Err(unavailable) => unavailable.clone(),
            };
            (index, snippet)
        })
        .collect()
}

#[cfg(test)]
thread_local! {
    pub(crate) static READ_GATE: std::cell::RefCell<Option<tokio::sync::oneshot::Receiver<()>>> =
        const { std::cell::RefCell::new(None) };
}

impl Session {
    fn matches(&self, generation: u64) -> bool {
        self.generation == generation
    }

    fn items(&self) -> Vec<Item> {
        self.entries
            .iter()
            .map(|entry| Item {
                text: entry.path.clone(),
                enabled: true,
            })
            .collect()
    }
}

impl Foundation {
    pub(crate) fn recent_locations(&self) -> Option<&Session> {
        self.popup.as_ref()?;
        self.recent_locations
            .as_ref()
            .filter(|session| session.matches(self.popup_generation))
    }

    pub(crate) fn open_recent_locations(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog.is_some() || self.menu.is_some() {
            return;
        }
        if self.recent_locations().is_some() {
            let session = self.recent_locations.as_mut().unwrap();
            session.changed_only = !session.changed_only;
            self.sync_recent_locations(cx);
            cx.notify();
            return;
        }
        self.flush_pending_command(cx);
        self.sync_navigation_history();
        let a = cx.global::<ThemeAdapter>();
        let lines = snippet_line_count(a);
        let bytes = snippet_line_bytes(a);
        let entries: Vec<_> = self
            .history
            .recent()
            .iter()
            .enumerate()
            .rev()
            .map(|(index, recent)| {
                let path = recent.location.key.path();
                let relative = self
                    .canonical_file_operation_root
                    .as_ref()
                    .and_then(|root| path.strip_prefix(root).ok())
                    .unwrap_or(path);
                let location = &recent.location;
                let open = self
                    .documents
                    .tabs
                    .iter()
                    .find(|doc| doc.key() == Some(&location.key));
                let snippet = open
                    .and_then(|doc| doc.buffer.as_ref())
                    .map_or(Snippet::Pending, |buffer| {
                        Snippet::from_buffer(buffer, location.byte, lines, bytes)
                    });
                let crumb = self
                    .outline_for(&location.key)
                    .map_or_else(String::new, |outline| {
                        outline
                            .data
                            .crumb_text(outline.snapshot_byte(location.byte))
                    });
                Entry {
                    index,
                    recent: recent.clone(),
                    path: relative.display().to_string(),
                    crumb,
                    snippet,
                }
            })
            .collect();
        if self.popup.is_some() {
            self.close_popup(window, cx);
        }
        self.begin_popup(true, window, cx);
        let max = cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize;
        let mut popup = crate::popup::Session::empty(max);
        let session = Session {
            shown: (0..entries.len()).collect(),
            entries,
            changed_only: false,
            applied_changed_only: Some(false),
            generation: self.popup_generation,
            load: None,
            pending_deletions: Rc::default(),
            perf_disk_count: None,
        };
        popup.state.set_items(session.items());
        self.popup = Some(popup);
        self.recent_locations = Some(session);
        self.load_recent_snippets(lines, bytes, cx);
        cx.notify();
    }

    fn load_recent_snippets(&mut self, lines: usize, bytes: usize, cx: &mut Context<Self>) {
        let session = self.recent_locations.as_mut().unwrap();
        let pending: Vec<_> = session
            .entries
            .iter()
            .filter(|entry| matches!(entry.snippet, Snippet::Pending))
            .map(|entry| (entry.index, entry.recent.location.clone()))
            .collect();
        if pending.is_empty() {
            return;
        }
        let root = self
            .canonical_file_operation_root
            .clone()
            .unwrap_or_default();
        let generation = session.generation;
        let project = self.project.as_ref().map(Entity::entity_id);
        let pending_deletions = session.pending_deletions.clone();
        #[cfg(test)]
        let gate = READ_GATE.with(|gate| gate.borrow_mut().take());
        session.load = Some(cx.spawn(async move |this, cx| {
            #[cfg(test)]
            if let Some(gate) = gate {
                let _ = gate.await;
            }
            let snippets = cx
                .background_executor()
                .spawn(async move { read_snippets(&root, pending, lines, bytes) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.project.as_ref().map(Entity::entity_id) != project {
                    return;
                }
                let mut session = this
                    .recent_locations
                    .as_mut()
                    .filter(|session| this.popup.is_some() && session.matches(generation));
                for (index, snippet) in snippets {
                    let target = pending_deletions.borrow_mut().remove(&index);
                    if let Some(target) = target {
                        remove_recent_history(&mut this.history, &target, &snippet);
                    } else if let Some(entry) = session.as_mut().and_then(|session| {
                        session
                            .entries
                            .iter_mut()
                            .find(|entry| entry.index == index)
                    }) {
                        entry.snippet = snippet;
                    }
                }
                if let Some(session) = session {
                    session.applied_changed_only = None;
                    this.sync_recent_locations(cx);
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn sync_recent_locations(&mut self, cx: &mut Context<Self>) {
        let (Some(session), Some(input), Some(popup)) = (
            &mut self.recent_locations,
            &self.line_input,
            &mut self.popup,
        ) else {
            return;
        };
        let query = input.text();
        let query_changed = popup.state.query() != query;
        if !query_changed && session.applied_changed_only == Some(session.changed_only) {
            return;
        }
        session.applied_changed_only = Some(session.changed_only);
        let rows: Vec<_> = session
            .entries
            .iter()
            .map(|entry| {
                (
                    entry.path.as_str(),
                    entry.crumb.as_str(),
                    entry.snippet.filter_text(),
                    entry.recent.changed,
                )
            })
            .collect();
        let matches = shown(&rows, &query, session.changed_only);
        if !query_changed && session.shown == matches {
            return;
        }
        let selected_index = if query_changed {
            None
        } else {
            popup
                .state
                .selected
                .and_then(|row| popup.state.filtered.get(row))
                .and_then(|matched| session.entries.get(matched.index))
                .map(|entry| entry.index)
        };
        session.shown = matches;
        popup.state.set_ranked(
            &query,
            session
                .shown
                .iter()
                .map(|&index| RankedMatch {
                    index,
                    matched: Match {
                        score: 0,
                        positions: Vec::new(),
                    },
                })
                .collect(),
        );
        if let Some(index) = selected_index
            && let Some(row) = session
                .shown
                .iter()
                .position(|&entry| session.entries[entry].index == index)
        {
            popup.state.select(row);
        }
        if query_changed && !session.shown.is_empty() {
            popup.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
        cx.notify();
    }

    pub(crate) fn recent_locations_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        // The workbench action is gated while the popup owns the query.
        if window.bindings_for_action(&actions::RecentLocations).iter().any(|binding| {
            matches!(binding.keystrokes(), [stroke] if event.keystroke.should_match(stroke))
        }) {
            if !event.is_held {
                self.open_recent_locations(window, cx);
            }
            return true;
        }
        let key = event.keystroke.key.as_str();
        if matches!(key, "backspace" | "delete") && !event.keystroke.modifiers.modified() {
            let input = self.line_input.as_ref().unwrap();
            if input.composition().is_some() {
                if key == "backspace" {
                    self.backspace_recent_composition(window, cx);
                }
                return true;
            }
            if key == "delete" || input.buffer.is_empty() {
                self.delete_recent_location(cx);
                return true;
            }
        }
        if !matches!(
            key,
            "up" | "down" | "pageup" | "pagedown" | "enter" | "escape" | "tab"
        ) {
            return false;
        }
        if self
            .line_input
            .as_ref()
            .is_some_and(|input| input.composition().is_some())
        {
            match key {
                "enter" => self.commit_composition(),
                "escape" => self.clear_composition(),
                "tab" => return self.line_input_key(event, cx),
                _ => return true,
            }
            self.reset_caret(cx);
            self.sync_recent_locations(cx);
            window.notify_text_input_changed(&self.focus_handle);
            return true;
        }
        self.sync_recent_locations(cx);
        let popup = self.popup.as_mut().unwrap();
        match popup.state.key(key) {
            Effect::Move => {
                if let Some(row) = popup.state.selected {
                    popup.scroll.scroll_to_item(row, ScrollStrategy::Top);
                }
                cx.notify();
            }
            Effect::Accept(index) => self.accept_recent_location(index, window, cx),
            Effect::Close => self.close_popup(window, cx),
            Effect::None => {}
        }
        true
    }

    fn backspace_recent_composition(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mark = self.line_input.as_ref().unwrap().composition().unwrap();
        let mut range = mark.selected.clone();
        if range.is_empty() {
            let Some((start, _)) = mark.text[..range.end].grapheme_indices(true).next_back() else {
                return;
            };
            range.start = start;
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
        self.sync_recent_locations(cx);
    }

    fn delete_recent_location(&mut self, cx: &mut Context<Self>) {
        self.sync_recent_locations(cx);
        let popup = self.popup.as_mut().unwrap();
        let Some(row) = popup.state.selected else {
            return;
        };
        let session = self.recent_locations.as_mut().unwrap();
        let entry = session.entries.remove(session.shown[row]);
        let pending = matches!(entry.snippet, Snippet::Pending);
        if pending {
            session
                .pending_deletions
                .borrow_mut()
                .insert(entry.index, entry.recent.location.clone());
            if let Some(load) = session.load.take() {
                // A deletion still needs the line after the picker closes.
                load.detach();
            }
        }
        popup.state.set_items(session.items());
        session.applied_changed_only = None;
        if !pending {
            remove_recent_history(&mut self.history, &entry.recent.location, &entry.snippet);
        }
        self.sync_recent_locations(cx);

        let popup = self.popup.as_mut().unwrap();
        if let Some(last) = popup.state.filtered.len().checked_sub(1) {
            let neighbour = row.min(last);
            popup.state.select(neighbour);
            popup.scroll.scroll_to_item(neighbour, ScrollStrategy::Top);
        }
    }

    fn accept_recent_location(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self
            .recent_locations()
            .and_then(|session| session.entries.get(index))
        else {
            return;
        };
        let location = entry.recent.location.clone();
        self.close_popup(window, cx);
        self.navigate_to_location(location, cx);
    }

    fn recent_location_row(&self, row: usize, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let session = self.recent_locations().unwrap();
        let index = session.shown[row];
        let entry = &session.entries[index];
        let entry_id = entry.index;
        let generation = session.generation;
        let popup = self.popup.as_ref().unwrap();
        let s = &a.scales;
        let c = &a.theme.color;
        let path_selector = format!("recent-locations-path-{}", entry.path);
        div()
            .id(("recent-locations-row", entry_id))
            .debug_selector(move || format!("recent-locations-row-{row}"))
            .h(row_height(a))
            .w_full()
            .flex()
            .flex_col()
            .rounded(length(s.radius.sm))
            .hover(|el| el.bg(color(c.fill_hover)))
            .when(popup.state.selected == Some(row), |el| {
                el.bg(color(c.fill_selected))
            })
            .overflow_hidden()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    if this.popup_generation == generation
                        && let Some(index) = this.recent_locations().and_then(|session| {
                            session
                                .entries
                                .iter()
                                .position(|entry| entry.index == entry_id)
                        })
                    {
                        this.accept_recent_location(index, window, cx);
                    }
                }),
            )
            .child(
                div()
                    .h(length(s.metric.picker_row_height))
                    .flex_shrink_0()
                    .px(length(s.metric.menu_row_padding_x))
                    .flex()
                    .items_center()
                    .gap(length(s.space.step_2))
                    .child(
                        div()
                            .debug_selector(move || path_selector.clone())
                            .truncate()
                            .child(entry.path.clone()),
                    )
                    .when(!entry.crumb.is_empty(), |el| {
                        el.child(
                            div()
                                .debug_selector(move || format!("recent-locations-crumb-{row}"))
                                .text_color(color(c.text_secondary))
                                .truncate()
                                .child(entry.crumb.clone()),
                        )
                    }),
            )
            .child(self.recent_location_snippet(entry, row, a))
            .into_any_element()
    }

    fn recent_location_snippet(&self, entry: &Entry, row: usize, a: &ThemeAdapter) -> Div {
        let s = &a.scales;
        let c = &a.theme.color;
        let label = match &entry.snippet {
            Snippet::Lines {
                buffer,
                lines,
                caret_line,
                ..
            } => {
                let path = &entry.recent.location.key;
                let tab_width = self
                    .documents
                    .tabs
                    .iter()
                    .find(|doc| doc.key() == Some(path))
                    .map_or(self.settings.tab_size as usize, |doc| {
                        doc.indentation(&self.settings).tab_width
                    });
                let style = code_preview::Style {
                    a,
                    line_height: length(s.typography.code_md.line),
                    tab_width,
                    skip: 0,
                    bytes: snippet_line_bytes(a),
                };
                let digits = lines.end.ilog10() as usize + 1;
                return div().children(lines.clone().map(|line| {
                    let marked = line == *caret_line;
                    let selector = if marked { "marked" } else { "line" };
                    code_preview::row(
                        ("recent-locations-snippet-line", line).into(),
                        format!("recent-locations-{selector}-{row}-{line}"),
                        Some((line + 1, digits)),
                        code_preview::line(buffer, line, &style),
                        code_preview::Marks {
                            highlights: vec![],
                            runs: None,
                            change: None,
                        },
                        &style,
                    )
                    .when(marked, |el| el.bg(color(c.editor_current_line)))
                }));
            }
            Snippet::Pending => "Loading preview…",
            Snippet::Missing => "File no longer exists",
            Snippet::Unavailable => "Preview unavailable",
        };
        div()
            .debug_selector(move || label.into())
            .h(length(s.typography.code_md.line))
            .px(length(s.metric.menu_row_padding_x))
            .text_color(color(c.text_muted))
            .child(label)
    }

    fn recent_location_query(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Stateful<Div> {
        let s = &a.scales;
        let owner = cx.entity();
        div()
            .id("recent-locations-filter")
            .debug_selector(|| "recent-locations-filter".into())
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
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        let Some((bounds, focus)) = owner.update(cx, |view, cx| {
                            let (popup, input) = (view.popup.as_ref()?, view.line_input.as_ref()?);
                            let bounds = paint_query(
                                view,
                                QueryPaint {
                                    input,
                                    placeholder: "Filter recent locations",
                                    scroll: &popup.query_scroll,
                                    target: Target::LineInput {
                                        session: view.popup_generation,
                                        revision: input.revision,
                                        generation: view.input.composition_generation,
                                    },
                                },
                                bounds,
                                window,
                                cx,
                            );
                            view.input.line_bounds = Some(bounds);
                            Some((bounds, view.focus_handle.clone()))
                        }) else {
                            return;
                        };
                        window.handle_input(
                            &focus,
                            ElementInputHandler::new(bounds, owner.clone()),
                            cx,
                        );
                    },
                )
                .absolute()
                .size_full(),
            )
    }

    fn recent_locations_header(
        &self,
        changed_only: bool,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Div {
        let s = &a.scales;
        let c = &a.theme.color;
        let title = if changed_only {
            "Recently Changed Locations"
        } else {
            "Recent Locations"
        };
        div()
            .h(length(s.metric.picker_input_height))
            .px(length(s.metric.menu_row_padding_x))
            .flex()
            .items_center()
            .justify_between()
            .gap(length(s.space.step_2))
            .border_b(length(s.border.hairline))
            .border_color(color(c.border_default))
            .child(
                div()
                    .debug_selector(move || title.into())
                    .truncate()
                    .child(title),
            )
            .child(
                div()
                    .id("recent-locations-changed-only")
                    .debug_selector(|| "recent-locations-changed-only".into())
                    .flex()
                    .items_center()
                    .flex_shrink_0()
                    .gap(length(s.space.step_1))
                    .h(length(s.metric.toolbar_button_height))
                    .px(length(s.space.step_2))
                    .rounded(length(s.radius.sm))
                    .cursor_pointer()
                    .text_color(color(c.text_primary))
                    .hover(|el| el.bg(color(c.fill_hover)))
                    .child(
                        commit_panel::checkbox(
                            "recent-locations-changed-only-check",
                            if changed_only { Check::On } else { Check::Off },
                            true,
                            a,
                        )
                        .debug_selector(|| "recent-locations-changed-only-check".into()),
                    )
                    .child("Show changed only")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_recent_locations(window, cx);
                    })),
            )
    }

    pub(crate) fn render_recent_locations(
        &self,
        popup: &crate::popup::Session,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let session = self.recent_locations()?;
        let size = window.viewport_size();
        let s = &a.scales;
        let c = &a.theme.color;
        let ring = a.theme.shadow.popover.ring.width;
        let inset = length(s.metric.menu_inset - ring);
        let row_height = row_height(a);
        let margin = length(s.space.step_2);
        let width = length(s.metric.recent_locations_width).min(size.width - margin * 2.);
        let top = length((f32::from(size.height) * s.metric.picker_top_fraction).round());
        let fit = ((size.height - top - length(s.metric.picker_input_height) * 2. - inset * 2.)
            / row_height) as usize;
        let count = session.shown.len();
        let message = if session.entries.is_empty() {
            "No recent locations"
        } else {
            "No matching locations"
        };
        let rows = count
            .max(1)
            .min(fit.max(1))
            .min(s.metric.picker_max_rows as usize);
        let panel = div()
            .id("recent-locations")
            .debug_selector(|| "recent-locations".into())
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
            .child(self.recent_locations_header(session.changed_only, a, cx))
            .child(self.recent_location_query(a, cx))
            .child(
                div()
                    .p(inset)
                    .when(count == 0, |el| {
                        el.child(
                            div()
                                .debug_selector(move || message.into())
                                .h(length(s.metric.picker_row_height))
                                .px(length(s.metric.menu_row_padding_x))
                                .flex()
                                .items_center()
                                .text_color(color(c.text_muted))
                                .child(message),
                        )
                    })
                    .when(count > 0, |el| {
                        el.child(
                            uniform_list(
                                "recent-locations-list",
                                count,
                                cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                                    let a = cx.global::<ThemeAdapter>();
                                    range
                                        .map(|row| this.recent_location_row(row, a, cx))
                                        .collect()
                                }),
                            )
                            .h(row_height * rows as f32)
                            .w_full()
                            .track_scroll(&popup.scroll),
                        )
                    }),
            )
            .when_some(session.perf_disk_count, |el, disk| {
                if count == session.entries.len()
                    && session
                        .entries
                        .iter()
                        .all(|entry| matches!(entry.snippet, Snippet::Lines { .. }))
                {
                    el.child(self.perf_recent_locations_paint(session.generation, count, disk))
                } else {
                    el
                }
            });
        Some(
            div()
                .id("recent-locations-overlay")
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

impl Session {
    pub(crate) fn measure_disk_loads(&mut self) -> usize {
        // A pending snippet can only become Lines through the closed-file reader.
        let count = self
            .entries
            .iter()
            .filter(|entry| matches!(entry.snippet, Snippet::Pending))
            .count();
        self.perf_disk_count = Some(count);
        count
    }
}

fn remove_recent_history(history: &mut History, target: &Location, snippet: &Snippet) {
    if let Some(index) = history
        .recent()
        .iter()
        .position(|recent| &recent.location == target)
    {
        history.remove_recent(index, |location| {
            location.key == target.key
                && (location.byte == target.byte
                    || matches!(snippet, Snippet::Lines { buffer, caret_line, .. }
                        if buffer.byte_to_line(location.byte) == *caret_line))
        });
    }
}

#[cfg(test)]
mod snippet_tests {
    use super::Snippet;
    use tempest_text::Buffer;

    #[test]
    fn filters_the_painted_snippet_with_a_bounded_lowercase_prefix() {
        let budget = 16;
        let source = format!("VISIBLE_PREFIX!É{}", "X".repeat(1 << 20));
        let snippet = Snippet::from_buffer(&Buffer::new(&source), 0, 1, budget);
        let text = snippet.filter_text();
        assert!(
            text.len() <= budget,
            "snippet filter text has {} bytes for a {budget}-byte line budget",
            text.len()
        );
        assert_eq!(text, "visible_prefix!");
    }
}

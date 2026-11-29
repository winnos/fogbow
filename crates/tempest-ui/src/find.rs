//! The docked find bar uses the shell's single-line input and focus paths.
use crate::{
    actions,
    foundation::Foundation,
    state::{
        actions::{ActionContext, ActionId},
        find::{CompiledQuery, Counter, Field, FindBar, Key, Marks, REPLACE_ALL_MAX, Request},
        focus::FocusRegion,
        measurement::Target,
        tooltip::{Content, Rect},
    },
    theme_adapter::{ThemeAdapter, color, length, rotation},
};
use gpui::{prelude::*, *};
use tempest_text::{
    Buffer, EditKind, SearchQuery, Seek, Selection, SelectionSet, replace_transaction,
};

#[cfg(test)]
thread_local! {
    pub(crate) static FIND_SELECTION_NOTIFICATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) type FindGate = (
    futures::channel::oneshot::Receiver<()>,
    std::rc::Rc<std::cell::Cell<bool>>,
);

macro_rules! find_actions {
    ($($id:ident => $method:ident),* $(,)?) => {
        pub(crate) fn register(mut element: Stateful<Div>, context: &ActionContext, cx: &Context<Foundation>) -> Stateful<Div> {
            $(if ActionId::$id.spec().enabled(context, true) {
                element = element.on_action(cx.listener(|this, _: &actions::$id, window, cx| this.$method(window, cx)));
            })*
            element
        }
    };
}
find_actions! {
    Find => open_find, FindNext => find_next, FindPrevious => find_previous,
    ToggleFindCaseSensitive => toggle_find_case,
    ToggleFindWholeWord => toggle_find_word,
    ToggleFindRegex => toggle_find_regex,
    ToggleFindInSelection => toggle_find_scope,
    SelectAllMatches => select_all_matches,
    Replace => open_replace, ReplaceOne => replace_one, ReplaceAll => replace_all,
}

impl Foundation {
    pub fn arrange_find(
        &mut self,
        step: crate::state::scenes::Step,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::state::scenes::Step;
        self.flush_pending_syntax(cx);
        self.commit_composition();
        let doc = self.documents.active().expect("scene document");
        let buffer = doc.buffer.as_ref().expect("scene buffer");
        let range = match step {
            Step::Replace => buffer.line_to_byte(19)..buffer.line_to_byte(19),
            Step::FindInSelection => buffer.line_to_byte(17)..buffer.line_to_byte(34),
            _ => buffer.line_to_byte(4)..buffer.line_to_byte(4),
        };
        let id = doc.id;
        self.documents.get_mut(id).unwrap().selections = SelectionSet {
            selections: vec![Selection {
                anchor: range.start,
                head: range.end,
            }],
        };
        if step == Step::Replace {
            self.open_replace(window, cx);
        } else {
            self.open_find(window, cx);
        }
        if step == Step::FindInvalidRegex {
            self.toggle_find_regex(window, cx);
        }
        let query = match step {
            Step::FindBar => "session",
            Step::Replace => "cached",
            Step::FindNoResults => "sesion",
            Step::FindInvalidRegex => r"(?<=this\.)options",
            Step::FindInSelection => "this",
            _ => unreachable!("find scene step"),
        };
        self.replace_text_in_range(None, query, window, cx);
        // Establish the active document before capturing its selection as scope.
        self.sync_find(window, cx);
        if step == Step::FindInSelection {
            self.toggle_find_scope(window, cx);
            self.sync_find(window, cx);
        }
        if step == Step::Replace {
            self.focus_find_field(Field::Replace, window, cx);
            self.replace_text_in_range(None, "entry", window, cx);
        }
    }

    pub fn arrange_find_ready(
        &mut self,
        step: crate::state::scenes::Step,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        use crate::state::scenes::Step;
        let Some(key) = self.wanted_find_key() else {
            return false;
        };
        let bar = self.find.as_ref().unwrap();
        if bar.last_applied.as_ref() != Some(&key)
            || bar.requests.running.is_some()
            || bar.requests.queued.is_some()
        {
            return false;
        }
        if step == Step::FindInSelection
            && matches!(
                bar.counter,
                Counter::Count {
                    current: Some(1),
                    total: 4,
                    capped: false
                }
            )
        {
            self.find_next(window, cx);
        }
        if step == Step::Replace {
            let doc = self.documents.active().unwrap();
            if let Some(current) = doc.find.current.clone()
                && doc.selections.selections[0].range() != current
            {
                self.select_find_match(current, window, cx);
            }
        }
        let bar = self.find.as_ref().unwrap();
        match step {
            Step::FindBar => bar.counter.text() == "3 of 12",
            Step::Replace => bar.counter.text() == "2 of 3",
            Step::FindNoResults => bar.counter == Counter::NoResults,
            Step::FindInvalidRegex => {
                bar.counter == Counter::Invalid("Look-around is not supported".into())
            }
            Step::FindInSelection => bar.counter.text() == "2 of 4",
            _ => false,
        }
    }

    fn replace_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !ActionId::ReplaceAll
            .spec()
            .enabled(&self.action_context(), true)
        {
            return;
        }
        self.flush_pending_syntax(cx);
        self.commit_composition();
        let Some(query) = self.fresh_find_query() else {
            return;
        };
        let Some(Ok(template)) = &self.find.as_ref().unwrap().template else {
            return;
        };
        let doc = self.documents.active().unwrap();
        let replacements = query.replacements(
            doc.buffer.as_ref().unwrap(),
            &doc.find.scope,
            template,
            REPLACE_ALL_MAX + 1,
        );
        if replacements.capped || replacements.edits.len() > REPLACE_ALL_MAX {
            self.find.as_mut().unwrap().counter =
                Counter::Refused(format!("Too many matches to replace ({REPLACE_ALL_MAX}+)"));
            cx.notify();
            return;
        }
        crate::measurement::record(|m| m.replace_match_count = replacements.edits.len());
        if replacements.edits.is_empty() {
            return;
        }
        let tx = replace_transaction(
            doc.buffer.as_ref().unwrap(),
            &doc.selections,
            &replacements.edits,
        )
        .expect("canonical replacement ranges");
        self.break_edit_run();
        self.tooltips.hide_on_input();
        self.diagnostic_hover.hide();
        let start = self.input_started();
        if self.input.key_started.is_none() {
            crate::measurement::record(|m| m.input(start));
        }
        let now = self.input_now();
        let doc = self
            .documents
            .active
            .and_then(|id| self.documents.get_mut(id))
            .unwrap();
        doc.apply(&tx, EditKind::Isolated, now)
            .expect("writable replacements");
        doc.viewport.borrow_mut().reveal_caret = true;
        crate::measurement::record(|m| {
            m.edited(
                start,
                Target::Document(doc.id, doc.version, self.input.composition_generation),
            )
        });
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.focus_handle);
    }

    pub(crate) fn replace_open(&self) -> bool {
        self.find_open()
            && self.find.as_ref().is_some_and(|bar| bar.replace_wanted)
            && self
                .documents
                .active()
                .is_some_and(|doc| doc.buffer.is_some() && doc.read_only_reason.is_none())
    }

    fn open_replace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_find(window, cx);
        if let Some(bar) = &mut self.find {
            bar.replace_wanted = true;
        }
    }

    fn replace_one(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !ActionId::ReplaceOne
            .spec()
            .enabled(&self.action_context(), true)
        {
            return;
        }
        self.flush_pending_syntax(cx);
        self.commit_composition();
        let Some(query) = self.fresh_find_query() else {
            return;
        };
        let bar = self.find.as_ref().unwrap();
        let Some(Ok(template)) = &bar.template else {
            return;
        };
        let doc = self.documents.active().unwrap();
        let Some(current) = doc.find.current.clone() else {
            return;
        };
        let Some(text) =
            query.replacement_for_match(doc.buffer.as_ref().unwrap(), current.clone(), template)
        else {
            return;
        };
        let end = current.start + text.len();
        let seek = if current.is_empty() {
            Seek::After
        } else {
            Seek::AtOrAfter
        };
        let tx = replace_transaction(
            doc.buffer.as_ref().unwrap(),
            &doc.selections,
            &[(current, text)],
        )
        .expect("canonical replacement range");
        self.break_edit_run();
        self.tooltips.hide_on_input();
        self.diagnostic_hover.hide();
        let start = self.input_started();
        if self.input.key_started.is_none() {
            crate::measurement::record(|m| m.input(start));
        }
        let now = self.input_now();
        let doc = self
            .documents
            .active
            .and_then(|id| self.documents.get_mut(id))
            .unwrap();
        doc.apply(&tx, EditKind::Isolated, now)
            .expect("writable replacement");
        doc.viewport.borrow_mut().reveal_caret = true;
        let next = query.seek(doc.buffer.as_ref().unwrap(), &doc.find.scope, end, seek);
        // This edit targets the document even while a bar field owns input.
        let target = Target::Document(doc.id, doc.version, self.input.composition_generation);
        crate::measurement::record(|m| m.edited(start, target));
        if let Some(next) = next {
            self.select_find_match(next, window, cx);
        } else {
            let doc = self
                .documents
                .active
                .and_then(|id| self.documents.get_mut(id))
                .unwrap();
            doc.selections = SelectionSet::caret(end);
            doc.find.current = None;
            self.reset_caret(cx);
            self.notify_find_selection_changed(window);
        }
        self.find.as_mut().unwrap().changed_since_navigation = true;
    }

    fn select_all_matches(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !ActionId::SelectAllMatches
            .spec()
            .enabled(&self.action_context(), true)
        {
            return;
        }
        self.flush_pending_syntax(cx);
        self.commit_composition();
        let Some(query) = self.fresh_find_query() else {
            return;
        };
        let doc = self.documents.active().unwrap();
        let Some(current) = &doc.find.current else {
            return;
        };
        let mut ranges = if !doc.find.capped {
            doc.find.ranges.as_ref().clone()
        } else {
            query
                .find(
                    doc.buffer.as_ref().unwrap(),
                    &doc.find.scope,
                    usize::MAX,
                    &|| false,
                )
                .unwrap()
                .ranges
        };
        let Some(index) = ranges.iter().position(|range| range == current) else {
            return;
        };
        let capped = ranges.len() > SelectionSet::MAX;
        ranges.rotate_left(index);
        ranges.truncate(SelectionSet::MAX);
        let mut selections = SelectionSet {
            selections: ranges
                .into_iter()
                .map(|range| Selection {
                    anchor: range.start,
                    head: range.end,
                })
                .collect(),
        };
        selections.normalize();
        self.break_edit_run();
        self.tooltips.hide_on_input();
        self.diagnostic_hover.hide();
        if self.input.key_started.is_none() {
            crate::measurement::record(|m| m.input(crate::measurement::now()));
        }
        let doc = self
            .documents
            .active
            .and_then(|id| self.documents.get_mut(id))
            .unwrap();
        doc.selections = selections;
        doc.viewport.borrow_mut().reveal_caret = true;
        self.close_find(window, cx);
        self.reset_caret(cx);
        if capped {
            self.note_selection_cap();
        }
        self.notify_find_selection_changed(window);
    }

    fn toggle_find_scope(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !ActionId::ToggleFindInSelection
            .spec()
            .enabled(&self.action_context(), true)
        {
            return;
        }
        self.flush_pending_syntax(cx);
        self.commit_composition();
        let doc = self
            .documents
            .active
            .and_then(|id| self.documents.get_mut(id))
            .unwrap();
        let bar = self.find.as_mut().unwrap();
        if bar.in_selection {
            doc.find.scope.clear();
            bar.in_selection = false;
        } else {
            let mut ranges: Vec<_> = doc
                .selections
                .selections
                .iter()
                .filter(|selection| !selection.is_empty())
                .map(|selection| selection.range())
                .collect();
            if ranges.is_empty() {
                return;
            }
            ranges.sort_by_key(|range| (range.start, range.end));
            doc.find.scope = ranges;
            bar.in_selection = true;
        }
        bar.changed_since_navigation = true;
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.focus_handle);
    }

    fn toggle_find_case(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_find_option(ActionId::ToggleFindCaseSensitive, window, cx);
    }
    fn toggle_find_word(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_find_option(ActionId::ToggleFindWholeWord, window, cx);
    }
    fn toggle_find_regex(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_find_option(ActionId::ToggleFindRegex, window, cx);
    }
    fn toggle_find_option(&mut self, id: ActionId, window: &mut Window, cx: &mut Context<Self>) {
        if !id.spec().enabled(&self.action_context(), true) {
            return;
        }
        self.flush_pending_syntax(cx);
        self.commit_composition();
        let bar = self.find.as_mut().unwrap();
        match id {
            ActionId::ToggleFindCaseSensitive => bar.options.case_sensitive ^= true,
            ActionId::ToggleFindWholeWord => bar.options.whole_word ^= true,
            ActionId::ToggleFindRegex => bar.options.regex ^= true,
            _ => unreachable!(),
        }
        bar.changed_since_navigation = true;
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.focus_handle);
    }

    pub fn find_open(&self) -> bool {
        self.find.as_ref().is_some_and(|bar| !bar.closed)
    }

    pub(crate) fn line_measurement_target(&self) -> Option<Target> {
        let input = self.text_target()?;
        Some(if self.line_input.is_some() {
            Target::LineInput {
                session: self.popup_generation,
                revision: input.revision,
                generation: self.input.composition_generation,
            }
        } else {
            Target::FindField {
                replace: self.find.as_ref()?.focused == Field::Replace,
                revision: input.revision,
                generation: self.input.composition_generation,
            }
        })
    }

    pub(crate) fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_pending_syntax(cx);
        self.commit_composition();
        let Some(doc) = self.documents.active() else {
            return;
        };
        let Some(buffer) = &doc.buffer else { return };
        let selection = doc.selections.selections[0];
        let range = if selection.is_empty() {
            tempest_text::word_range_at_offset(buffer, selection.head).ok()
        } else {
            Some(selection.range())
        };
        let seed = range
            .and_then(|range| buffer.slice(range).ok())
            .map(|text| text.to_string())
            .filter(|text| !text.is_empty() && !text.contains(['\n', '\r']));
        let anchor = selection.range().start;
        let bar = self.find.get_or_insert_with(FindBar::default);
        bar.closed = false;
        bar.replace_wanted = false;
        bar.focused = Field::Find;
        bar.changed_since_navigation = false;
        if let Some(seed) = seed {
            let seed = if bar.options.regex {
                tempest_text::escape(&seed)
            } else {
                seed
            };
            let revision = bar.query.revision + 1;
            bar.query = Default::default();
            bar.query.buffer = Buffer::new(&seed);
            bar.query.revision = revision;
        }
        bar.query.selections = SelectionSet {
            selections: vec![Selection {
                anchor: 0,
                head: bar.query.buffer.len_bytes(),
            }],
        };
        bar.opened_query = bar.query.text();
        bar.opened_options = bar.options;
        bar.last_applied = None;
        bar.requests.wanted = None;
        let marks = &mut self
            .documents
            .active
            .and_then(|id| self.documents.get_mut(id))
            .unwrap()
            .find;
        marks.anchor = anchor;
        marks.current = None;
        marks.key = None;
        self.focus_region(FocusRegion::Find, window, cx);
        self.reset_caret(cx);
    }

    pub(crate) fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_pending_syntax(cx);
        self.commit_composition();
        if let Some(bar) = &mut self.find {
            bar.closed = true;
            bar.in_selection = false;
            bar.requests.wanted = None;
            bar.requests.queued = None;
            if let Some(running) = &bar.requests.running {
                running
                    .cancelled
                    .store(true, std::sync::atomic::Ordering::Relaxed);
            }
        }
        for doc in &mut self.documents.tabs {
            doc.find = Default::default();
        }
        self.input.line_bounds = None;
        self.focus_editor(window, cx);
    }

    fn find_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.navigate_find(false, window, cx);
    }
    fn find_previous(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.navigate_find(true, window, cx);
    }
    fn navigate_find(&mut self, previous: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.input.key_started.is_none() {
            crate::measurement::record(|m| m.input(self.input_started()));
        }
        self.flush_pending_syntax(cx);
        self.commit_composition();
        if self
            .find
            .as_ref()
            .is_none_or(|bar| bar.query.text().is_empty())
        {
            self.open_find(window, cx);
            return;
        }
        let closed = !self.find_open();
        if closed
            && let Some(doc) = self
                .documents
                .active
                .and_then(|id| self.documents.get_mut(id))
        {
            let selection = doc.selections.selections[0].range();
            doc.find.anchor = if previous {
                selection.start
            } else {
                selection.end
            };
            doc.find.current = None;
        }
        let Some(query) = self.fresh_find_query() else {
            return;
        };
        let doc = self.documents.active().unwrap();
        let current = if closed {
            None
        } else {
            doc.find.current.as_ref()
        };
        let (from, seek) = match (current, previous) {
            (Some(current), false) => (current.start, Seek::After),
            (Some(current), true) => (current.start, Seek::Before),
            (None, false) => (doc.find.anchor, Seek::AtOrAfter),
            (None, true) => (doc.find.anchor, Seek::Before),
        };
        let seek_match = |from, seek| {
            doc.find.seek(from, seek).unwrap_or_else(|()| {
                query.seek(doc.buffer.as_ref().unwrap(), &doc.find.scope, from, seek)
            })
        };
        let mut found = seek_match(from, seek);
        if closed && !previous && found.as_ref() == Some(&doc.selections.selections[0].range()) {
            found = seek_match(from, Seek::After);
        }
        if let Some(found) = found {
            self.select_find_match(found, window, cx);
        }
    }

    fn fresh_find_query(&mut self) -> Option<SearchQuery> {
        let bar = self.find.as_mut()?;
        let doc = self
            .documents
            .active
            .and_then(|id| self.documents.get_mut(id))?;
        let key = Key {
            document: doc.id,
            version: doc.version,
            query: bar.query.text(),
            options: bar.options,
            scope: if bar.closed {
                Vec::new()
            } else {
                doc.find.scope.clone()
            },
        };
        let refused =
            matches!(bar.counter, Counter::Refused(_)) && doc.find.key.as_ref() == Some(&key);
        let query = if let Some(compiled) = &bar.compiled
            && compiled.text == key.query
            && compiled.options == key.options
        {
            Some(compiled.query.clone())
        } else {
            match SearchQuery::new(&key.query, key.options) {
                Ok(query) => query,
                Err(error) => {
                    bar.counter = Counter::Invalid(error.message);
                    doc.find.ranges = Default::default();
                    doc.find.current = None;
                    return None;
                }
            }
        };
        let Some(query) = query else {
            bar.counter = Counter::Empty;
            return None;
        };
        if doc.find.key.as_ref() != Some(&key) {
            let buffer = doc.buffer.as_ref()?;
            let keep_current = doc
                .find
                .key
                .as_ref()
                .is_some_and(|old| old.query == key.query && old.options == key.options);
            let current = doc
                .find
                .current
                .as_ref()
                .filter(|_| keep_current)
                .filter(|current| {
                    query
                        .seek(buffer, &key.scope, current.start, Seek::AtOrAfter)
                        .as_ref()
                        == Some(*current)
                })
                .cloned()
                .or_else(|| query.seek(buffer, &key.scope, doc.find.anchor, Seek::AtOrAfter));
            let matches = query
                .find(buffer, &key.scope, Marks::LIMIT, &|| false)
                .unwrap();
            doc.find.publish(key.clone(), matches);
            doc.find.current = current;
        }
        if doc.find.current.is_none() {
            doc.find.current = doc
                .find
                .seek(doc.find.anchor, Seek::AtOrAfter)
                .unwrap_or_else(|()| {
                    query.seek(
                        doc.buffer.as_ref()?,
                        &doc.find.scope,
                        doc.find.anchor,
                        Seek::AtOrAfter,
                    )
                });
        }
        bar.compiled = Some(CompiledQuery {
            text: key.query,
            options: key.options,
            query: query.clone(),
        });
        if !refused {
            bar.counter = Counter::from_marks(&doc.find);
        }
        bar.validate_replacement(&doc.find);
        Some(query)
    }

    fn select_find_match(
        &mut self,
        range: std::ops::Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.break_edit_run();
        self.tooltips.hide_on_input();
        self.diagnostic_hover.hide();
        let doc = self
            .documents
            .active
            .and_then(|id| self.documents.get_mut(id))
            .unwrap();
        doc.selections = SelectionSet {
            selections: vec![Selection {
                anchor: range.start,
                head: range.end,
            }],
        };
        doc.find.anchor = range.start;
        doc.find.current = Some(range);
        doc.viewport.borrow_mut().reveal_caret = true;
        let bar = self.find.as_mut().unwrap();
        bar.reveal_current.set(true);
        if !matches!(bar.counter, Counter::Refused(_)) {
            bar.counter = Counter::from_marks(&doc.find);
        }
        bar.changed_since_navigation = true;
        self.reset_caret(cx);
        self.notify_find_selection_changed(window);
    }

    fn notify_find_selection_changed(&self, window: &mut Window) {
        window.notify_text_input_changed({
            #[cfg(test)]
            FIND_SELECTION_NOTIFICATIONS.with(|calls| calls.set(calls.get() + 1));
            &self.focus_handle
        });
    }

    fn escape_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_pending_syntax(cx);
        self.commit_composition();
        let changed = self.find.as_ref().is_some_and(|bar| {
            bar.changed_since_navigation
                || bar.query.text() != bar.opened_query
                || bar.options != bar.opened_options
        });
        if changed
            && self.fresh_find_query().is_some()
            && let Some(current) = self
                .documents
                .active()
                .and_then(|doc| doc.find.current.clone())
        {
            if self.input.key_started.is_none() {
                crate::measurement::record(|m| m.input(self.input_started()));
            }
            self.select_find_match(current, window, cx);
        }
        self.close_find(window, cx);
    }

    pub(crate) fn sync_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find_open() && self.documents.active().is_none() {
            self.close_find(window, cx);
        }
        if !self.find_open() {
            return;
        }
        if !self.replace_open() && self.find.as_ref().unwrap().focused == Field::Replace {
            self.focus_find_field(Field::Find, window, cx);
        }
        let active = self.documents.active;
        let bar = self.find.as_mut().unwrap();
        if bar.active_document != active {
            bar.in_selection = false;
            if let Some(previous) = bar
                .active_document
                .and_then(|id| self.documents.get_mut(id))
            {
                previous.find = Default::default();
            }
            bar.active_document = active;
            let doc = self
                .documents
                .active
                .and_then(|id| self.documents.get_mut(id))
                .unwrap();
            doc.find = Marks::default();
            doc.find.anchor = doc.selections.selections[0].range().start;
        }
        let Some(key) = self.wanted_find_key() else {
            return;
        };
        let bar = self.find.as_mut().unwrap();
        bar.changed_since_navigation |=
            key.query != bar.opened_query || key.options != bar.opened_options;
        let doc = self.documents.get_mut(key.document).unwrap();
        if matches!(bar.counter, Counter::Refused(_)) && doc.find.key.as_ref() != Some(&key) {
            bar.counter = Counter::Empty;
        }
        bar.validate_replacement(&doc.find);
        if doc.find.key.as_ref() == Some(&key)
            || bar
                .requests
                .wanted
                .as_ref()
                .is_some_and(|(_, wanted)| wanted == &key)
        {
            return;
        }
        if key.query.is_empty() {
            let anchor = doc.find.anchor;
            let scope = doc.find.scope.clone();
            doc.find = Marks::default();
            doc.find.anchor = anchor;
            doc.find.scope = scope;
            doc.find.key = Some(key);
            bar.counter = Counter::Empty;
            bar.search_started = None;
            bar.requests.wanted = None;
            bar.requests.queued = None;
            if let Some(running) = &bar.requests.running {
                running
                    .cancelled
                    .store(true, std::sync::atomic::Ordering::Relaxed);
            }
            crate::measurement::record(|m| m.find_match_count = 0);
            return;
        }
        if doc.find.key.as_ref().is_some_and(|old| {
            old.query != key.query
                || old.options != key.options
                || (old.version == key.version && old.scope != key.scope)
        }) {
            doc.find.ranges = Default::default();
            doc.find.current = None;
            doc.find.key = None;
        }
        let request = bar.request(
            key,
            doc.buffer.as_ref().unwrap().snapshot(),
            self.input.epoch.elapsed(),
            &doc.find,
        );
        let request_id = bar.requests.wanted.as_ref().unwrap().0;
        let delay = std::time::Duration::from_secs_f32(
            cx.global::<ThemeAdapter>()
                .scales
                .motion
                .find_searching_delay_ms
                / 1000.,
        );
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |this, cx| {
                if let Some(bar) = &mut this.find
                    && !bar.closed
                    && bar.search_started.is_some()
                    && !matches!(bar.counter, Counter::Refused(_))
                    && bar
                        .requests
                        .wanted
                        .as_ref()
                        .is_some_and(|(id, _)| *id == request_id)
                {
                    bar.counter = Counter::Searching;
                    cx.notify();
                }
            });
        })
        .detach();
        if let Some(request) = request {
            self.start_find_job(request, cx);
        }
    }

    fn wanted_find_key(&self) -> Option<Key> {
        let bar = self.find.as_ref().filter(|bar| !bar.closed)?;
        let doc = self.documents.active()?;
        doc.buffer.as_ref()?;
        Some(Key {
            document: doc.id,
            version: doc.version,
            query: bar.query.text(),
            options: bar.options,
            scope: doc.find.scope.clone(),
        })
    }

    fn start_find_job(&mut self, request: Request, cx: &mut Context<Self>) {
        let id = request.id;
        let task = cx.background_executor().spawn(async move { request.run() });
        #[cfg(test)]
        let gate = self.find_gate.take();
        cx.spawn(async move |this, cx| {
            let results = task.await;
            #[cfg(test)]
            if let Some((release, ready)) = gate {
                ready.set(true);
                let _ = release.await;
            }
            let _ = this.update(cx, |this, cx| {
                if let (Some(results), Some(key)) = (results, this.wanted_find_key()) {
                    let bar = this.find.as_mut().unwrap();
                    let scroll = bar.last_applied.as_ref().is_none_or(|previous| {
                        previous.document != key.document
                            || previous.query != key.query
                            || previous.options != key.options
                            || (previous.version == key.version && previous.scope != key.scope)
                    });
                    let doc = this.documents.get_mut(key.document).unwrap();
                    let refused = (matches!(bar.counter, Counter::Refused(_))
                        && doc.find.key.as_ref() == Some(&key))
                    .then(|| bar.counter.clone());
                    if bar.apply_results(results, &key, &mut doc.find) {
                        if let Some(refused) = refused {
                            bar.counter = refused;
                        }
                        bar.reveal_current.set(scroll);
                        bar.last_applied = Some(key);
                        let target = Target::FindField {
                            replace: false,
                            revision: bar.query.revision,
                            generation: this.input.composition_generation,
                        };
                        let at = crate::measurement::now();
                        crate::measurement::record(|m| {
                            m.find_results_applied(target, at, doc.find.ranges.len())
                        });
                    }
                }
                let next = this.find.as_mut().and_then(|bar| bar.requests.finished(id));
                if let Some(next) = next {
                    this.start_find_job(next, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn find_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.find_open() || self.popup.is_some() {
            return false;
        }
        if self.find_focused() {
            match event.keystroke.key.as_str() {
                "escape" => self.escape_find(window, cx),
                "enter"
                    if event.keystroke.modifiers
                        == gpui::Modifiers {
                            alt: true,
                            platform: true,
                            ..Default::default()
                        } =>
                {
                    // A keymap override can leave the Replace All chord unbound.
                    return false;
                }
                "enter" => {
                    if self
                        .text_target()
                        .is_some_and(|input| input.composition().is_some())
                    {
                        self.commit_composition();
                        self.reset_caret(cx);
                    } else if !event.keystroke.modifiers.shift
                        && self.find.as_ref().unwrap().focused == Field::Replace
                    {
                        self.replace_one(window, cx);
                    } else {
                        self.navigate_find(event.keystroke.modifiers.shift, window, cx);
                    }
                }
                "tab" => {
                    if self.replace_open() {
                        let field = if self.find.as_ref().unwrap().focused == Field::Find {
                            Field::Replace
                        } else {
                            Field::Find
                        };
                        self.focus_find_field(field, window, cx);
                    } else {
                        self.commit_composition();
                        self.reset_caret(cx);
                    }
                }
                _ => return self.line_input_key(event, cx),
            }
            true
        } else if self.editor_focused()
            && event.keystroke.key == "escape"
            && self.composition().is_none()
            && self
                .documents
                .active()
                .is_some_and(|doc| doc.selections.selections.len() == 1)
        {
            self.close_find(window, cx);
            true
        } else {
            false
        }
    }

    fn focus_find_field(&mut self, field: Field, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_pending_syntax(cx);
        self.commit_composition();
        self.find.as_mut().unwrap().focused = field;
        self.input.line_bounds = None;
        self.focus_region(FocusRegion::Find, window, cx);
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.focus_handle);
    }

    fn find_pointer(
        &mut self,
        field: Field,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_find_field(field, window, cx);
        let bar = self.find.as_ref().unwrap();
        let rect = match field {
            Field::Find => bar.query_bounds.get(),
            Field::Replace => bar.replacement_bounds.get(),
        };
        self.input.line_bounds = Some(Bounds::new(
            point(length(rect.x), length(rect.y)),
            size(length(rect.width), length(rect.height)),
        ));
        if let Some(utf16) = self.character_index_for_point(event.position, window, cx) {
            let bar = self.find.as_mut().unwrap();
            let input = match field {
                Field::Find => &mut bar.query,
                Field::Replace => &mut bar.replacement,
            };
            let byte = input.buffer.utf16_offset_to_byte(utf16);
            input.select_pointer(byte, event.modifiers.shift, event.click_count);
        }
        self.reset_caret(cx);
    }

    fn find_field(&self, which: Field, a: &ThemeAdapter, cx: &Context<Self>) -> Stateful<Div> {
        let s = &a.scales;
        let c = &a.theme.color;
        let focused = self.find_focused() && self.find.as_ref().unwrap().focused == which;
        let counter = &self.find.as_ref().unwrap().counter;
        let invalid = matches!(counter, Counter::Invalid(_))
            || (which == Field::Replace && matches!(counter, Counter::InvalidReplacement(_)));
        let owner = cx.entity();
        let replace = which == Field::Replace;
        let id = if replace {
            "replace-field"
        } else {
            "find-field"
        };
        div()
            .id(id)
            .debug_selector(move || id.into())
            .relative()
            .w(length(s.metric.find_field_width))
            .min_w(length(s.metric.find_field_min_width))
            .h(length(s.metric.find_field_height))
            .rounded(length(s.radius.sm))
            .bg(color(c.surface_editor))
            .border(length(if focused {
                s.border.focus
            } else {
                s.border.hairline
            }))
            .border_color(color(if focused {
                c.focus_ring
            } else if invalid {
                c.diag_error
            } else {
                c.border_default
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event, window, cx| {
                    this.find_pointer(which, event, window, cx)
                }),
            )
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        let focused = owner.read(cx).find_focused()
                            && owner.read(cx).find.as_ref().unwrap().focused == which;
                        let focus = owner.read(cx).focus_handle.clone();
                        let text_bounds = owner.update(cx, |view, cx| {
                            let bar = view.find.as_ref().unwrap();
                            let bounds = crate::popup::paint_query(
                                view,
                                crate::popup::QueryPaint {
                                    input: if replace {
                                        &bar.replacement
                                    } else {
                                        &bar.query
                                    },
                                    placeholder: if replace { "Replace" } else { "Find" },
                                    scroll: if replace {
                                        &bar.replacement_scroll
                                    } else {
                                        &bar.query_scroll
                                    },
                                    target: Target::FindField {
                                        replace,
                                        revision: if replace {
                                            bar.replacement.revision
                                        } else {
                                            bar.query.revision
                                        },
                                        generation: view.input.composition_generation,
                                    },
                                },
                                bounds,
                                window,
                                cx,
                            );
                            let field_bounds = if replace {
                                &bar.replacement_bounds
                            } else {
                                &bar.query_bounds
                            };
                            field_bounds.set(Rect {
                                x: bounds.origin.x.into(),
                                y: bounds.origin.y.into(),
                                width: bounds.size.width.into(),
                                height: bounds.size.height.into(),
                            });
                            bounds
                        });
                        if focused {
                            owner.update(cx, |view, _| view.input.line_bounds = Some(text_bounds));
                            window.handle_input(
                                &focus,
                                ElementInputHandler::new(text_bounds, owner.clone()),
                                cx,
                            );
                        }
                    },
                )
                .absolute()
                .top(length(s.space.step_0))
                .bottom(length(s.space.step_0))
                .left(length(s.space.step_0))
                .right(length(if replace {
                    s.space.step_0
                } else {
                    s.metric.find_toggle_size * 4. + s.space.step_0_5 * 3. + s.space.step_1
                })),
            )
    }

    fn replace_button(&self, id: ActionId, a: &ThemeAdapter, cx: &Context<Self>) -> Stateful<Div> {
        let s = &a.scales;
        let c = &a.theme.color;
        let enabled = self.find.as_ref().is_some_and(|bar| {
            matches!(bar.template, Some(Ok(_)))
                && !matches!(
                    bar.counter,
                    Counter::Invalid(_) | Counter::NoResults | Counter::Empty
                )
        });
        let name = if id == ActionId::ReplaceOne {
            "replace-one"
        } else {
            "replace-all"
        };
        let button = div()
            .id(name)
            .debug_selector(move || name.into())
            .h(length(s.metric.find_field_height))
            .min_w(length(s.metric.button_min_width))
            .px(length(s.space.step_3))
            .flex()
            .items_center()
            .justify_center()
            .rounded(length(s.radius.sm))
            .bg(color(if enabled {
                c.surface_overlay
            } else {
                c.fill_active
            }))
            .border(length(s.border.hairline))
            .border_color(color(if enabled {
                c.border_strong
            } else {
                c.border_default
            }))
            .text_size(length(s.typography.ui_md.size))
            .text_color(color(if enabled {
                c.text_primary
            } else {
                c.text_disabled
            }))
            .when(enabled, |el| {
                el.hover(|style| style.bg(color(c.fill_hover)))
                    .active(|style| style.bg(color(c.fill_active)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if id == ActionId::ReplaceOne {
                            this.replace_one(window, cx);
                        } else {
                            this.replace_all(window, cx);
                        }
                    }))
            })
            .child(id.spec().title);
        self.tooltips.anchor(
            name,
            Content::Text(find_action_tooltip(id, &actions::effective_keymap(cx))),
            button,
            a,
        )
    }

    fn replace_row(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Option<AnyElement> {
        if !self.replace_open() {
            return None;
        }
        let s = &a.scales;
        let c = &a.theme.color;
        Some(
            div()
                .id("replace-row")
                .debug_selector(|| "replace-row".into())
                .h(length(s.metric.find_row_height))
                .flex()
                .items_center()
                .gap(length(s.space.step_2))
                .px(length(s.space.step_2))
                .bg(color(c.surface_chrome))
                .border_b(length(s.border.hairline))
                .border_color(color(c.border_subtle))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(self.find_field(Field::Replace, a, cx))
                .child(self.replace_button(ActionId::ReplaceOne, a, cx))
                .child(self.replace_button(ActionId::ReplaceAll, a, cx))
                .into_any_element(),
        )
    }

    pub(crate) fn find_bar(&mut self, a: &ThemeAdapter, cx: &Context<Self>) -> Option<AnyElement> {
        if !self.find_open() {
            return None;
        }
        let s = &a.scales;
        let c = &a.theme.color;
        let invalid = matches!(
            self.find.as_ref().unwrap().counter,
            Counter::Invalid(_) | Counter::InvalidReplacement(_) | Counter::Refused(_)
        );
        let field = self.find_field(Field::Find, a, cx);
        let mut toggles = div()
            .absolute()
            .right(length(s.space.step_1))
            .h_full()
            .flex()
            .items_center()
            .gap(length(s.space.step_0_5));
        let options = self.find.as_ref().unwrap().options;
        for (id, icon, selected) in [
            (
                ActionId::ToggleFindCaseSensitive,
                "case",
                options.case_sensitive,
            ),
            (ActionId::ToggleFindWholeWord, "word", options.whole_word),
            (ActionId::ToggleFindRegex, "regex", options.regex),
        ] {
            let button = find_toggle(icon, selected, true, a).on_click(cx.listener(
                move |this, _, window, cx| {
                    this.toggle_find_option(id, window, cx);
                },
            ));
            toggles = toggles.child(self.tooltips.anchor(
                &format!("find-{icon}"),
                Content::Text(find_action_tooltip(id, &actions::effective_keymap(cx))),
                button,
                a,
            ));
        }
        let scope_enabled = ActionId::ToggleFindInSelection
            .spec()
            .enabled(&self.action_context(), true);
        let scope = find_toggle(
            "scope",
            self.find.as_ref().unwrap().in_selection,
            scope_enabled,
            a,
        )
        .when(scope_enabled, |el| {
            el.on_click(cx.listener(|this, _, window, cx| this.toggle_find_scope(window, cx)))
        });
        toggles = toggles.child(self.tooltips.anchor(
            "find-scope",
            Content::Text(find_action_tooltip(
                ActionId::ToggleFindInSelection,
                &actions::effective_keymap(cx),
            )),
            scope,
            a,
        ));
        let field = field.child(toggles);
        let counter = &self.find.as_ref().unwrap().counter;
        let counter_text = counter.text();
        let counter_ink = match counter {
            Counter::Searching => c.text_muted,
            Counter::Invalid(_) | Counter::InvalidReplacement(_) | Counter::Refused(_) => {
                c.diag_error
            }
            _ => c.text_secondary,
        };
        let previous = find_navigation_button(true, counter, a)
            .on_click(cx.listener(|this, _, window, cx| this.find_previous(window, cx)));
        let next = find_navigation_button(false, counter, a)
            .on_click(cx.listener(|this, _, window, cx| this.find_next(window, cx)));
        let previous = self.tooltips.anchor(
            "find-previous",
            Content::Text(
                ActionId::FindPrevious
                    .spec()
                    .effective_tooltip_lines(&actions::effective_keymap(cx))
                    .join("\n"),
            ),
            previous,
            a,
        );
        let next = self.tooltips.anchor(
            "find-next",
            Content::Text(
                ActionId::FindNext
                    .spec()
                    .effective_tooltip_lines(&actions::effective_keymap(cx))
                    .join("\n"),
            ),
            next,
            a,
        );
        let close = find_button("find-close", "icons/x.svg", 0., true, a)
            .on_click(cx.listener(|this, _, window, cx| this.close_find(window, cx)));
        let close = self.tooltips.anchor(
            "find-close",
            Content::Text("Close Find Bar ⎋".into()),
            close,
            a,
        );
        let find_row = div()
            .id("find-row")
            .debug_selector(|| "find-row".into())
            .flex_shrink_0()
            .h(length(s.metric.find_row_height))
            .flex()
            .items_center()
            .gap(length(s.space.step_2))
            .px(length(s.space.step_2))
            .bg(color(c.surface_chrome))
            .border_b(length(if self.replace_open() {
                s.space.step_0
            } else {
                s.border.hairline
            }))
            .border_color(color(c.border_subtle))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(field)
            .child(
                div()
                    .id("find-counter")
                    .debug_selector(|| "find-counter".into())
                    .min_w(length(s.metric.find_counter_min_width))
                    .max_w(length(s.metric.find_message_max_width))
                    .text_size(length(s.typography.ui_sm.size))
                    .line_height(length(s.typography.ui_sm.line))
                    .text_color(color(counter_ink))
                    .font_features(crate::theme_adapter::tabular_figures())
                    .text_ellipsis()
                    .flex()
                    .items_center()
                    .gap(length(s.space.step_1))
                    .when(invalid, |el| {
                        el.child(
                            svg()
                                .path("icons/circle-x.svg")
                                .size(length(s.metric.icon_sm))
                                .text_color(color(c.diag_error)),
                        )
                    })
                    .child(counter_text.clone())
                    .map(|element| {
                        self.tooltips.anchor(
                            "find-counter",
                            Content::Text(counter_text),
                            element,
                            a,
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .gap(length(s.space.step_1))
                    .child(previous)
                    .child(next),
            )
            .child(div().flex_1())
            .child(close);
        Some(
            div()
                .id("find-bar")
                .debug_selector(|| "find-bar".into())
                .flex_shrink_0()
                .flex()
                .flex_col()
                .child(find_row)
                .children(self.replace_row(a, cx))
                .into_any_element(),
        )
    }
}

fn find_action_tooltip(id: ActionId, keymap: &crate::state::keymap::Keymap) -> String {
    let mut text = id.spec().effective_tooltip_lines(keymap).join("\n");
    if keymap.effective_shortcut(id).is_none()
        && let Some((_, shortcut, _)) = keymap
            .context_defaults()
            .find(|(action, _, context)| *action == id && *context == "Find")
    {
        text = format!("{} ({})", id.spec().title, shortcut.text());
    }
    if id == ActionId::ToggleFindRegex {
        text.push_str("\nNo look-around or backreferences");
    }
    text
}

pub(crate) fn find_toggle(
    icon: &'static str,
    selected: bool,
    enabled: bool,
    a: &ThemeAdapter,
) -> Stateful<Div> {
    let c = &a.theme.color;
    let ink = if !enabled {
        c.text_disabled
    } else if selected {
        c.text_primary
    } else {
        c.text_muted
    };
    div()
        .id(format!("find-{icon}"))
        .debug_selector(move || format!("find-{icon}"))
        .group("find-toggle")
        .size(length(a.scales.metric.find_toggle_size))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(length(a.scales.radius.sm))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .text_color(color(ink))
        .when(selected, |el| {
            el.bg(color(c.fill_active))
                .border(length(a.scales.border.hairline))
                .border_color(color(c.border_strong))
        })
        .when(enabled, |el| {
            el.hover(|style| {
                style
                    .bg(color(if selected {
                        c.fill_active
                    } else {
                        c.fill_hover
                    }))
                    .text_color(color(c.text_primary))
            })
            .active(|style| style.bg(color(c.fill_active)))
        })
        .child(
            svg()
                .path(format!("icons/find-{icon}.svg"))
                .size(length(a.scales.metric.icon_sm))
                .text_color(color(ink))
                .when(enabled, |el| {
                    el.group_hover("find-toggle", |style| {
                        style.text_color(color(c.text_primary))
                    })
                }),
        )
}

fn find_button(
    id: &'static str,
    icon: &'static str,
    turns: f32,
    enabled: bool,
    a: &ThemeAdapter,
) -> Stateful<Div> {
    let ink = if enabled {
        a.theme.color.text_secondary
    } else {
        a.theme.color.text_disabled
    };
    div()
        .id(id)
        .debug_selector(move || id.into())
        .w(length(a.scales.metric.toolbar_button_width))
        .h(length(a.scales.metric.toolbar_button_height))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(length(a.scales.radius.sm))
        .text_color(color(ink))
        .when(enabled, |el| {
            el.hover(|style| style.bg(color(a.theme.color.fill_hover)))
                .active(|style| style.bg(color(a.theme.color.fill_active)))
        })
        .child(
            svg()
                .path(icon)
                .size(length(a.scales.metric.icon_sm))
                .text_color(color(ink))
                .with_transformation(rotation(turns)),
        )
}

pub(crate) fn find_navigation_button(
    previous: bool,
    counter: &Counter,
    a: &ThemeAdapter,
) -> Stateful<Div> {
    let enabled = !matches!(counter, Counter::NoResults | Counter::Invalid(_));
    find_button(
        if previous {
            "find-previous"
        } else {
            "find-next"
        },
        "icons/arrow-left.svg",
        if previous { 0.25 } else { -0.25 },
        enabled,
        a,
    )
}

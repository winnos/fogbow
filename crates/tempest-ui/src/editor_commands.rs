//! Editor actions share one registration list and the document command boundary.
use crate::{
    actions,
    foundation::Foundation,
    state::{
        actions::{ActionContext, ActionId},
        syntax::SyntaxCommand,
    },
};
use gpui::*;
use tempest_text::lines::{LineCommand, indent_transaction, line_transaction};
use tempest_text::{EditCommand, EditKind, Movement, move_selections};

enum Command {
    Move(Movement, bool),
    Syntax(SyntaxCommand),
    Unfold,
    FoldAll,
    UnfoldAll,
    LastEdit,
    Edit(EditCommand<'static>),
    Indent(bool),
    CopyReference,
    Lines(LineCommand),
    Carets(ActionId),
    Occurrences(ActionId),
}
macro_rules! commands {
    ($($id:ident => $command:expr,)*) => {
        pub(crate) fn register(
            mut element: Stateful<Div>,
            context: &ActionContext,
            measuring: bool,
            cx: &Context<Foundation>,
        ) -> Stateful<Div> {
            $(if ActionId::$id.spec().enabled(context, true) {
                element = if measuring && matches!(
                    ActionId::$id,
                    ActionId::MoveLeft | ActionId::MoveRight | ActionId::MoveUp | ActionId::MoveDown
                ) {
                    element.on_action(cx.listener(|this, _: &actions::$id, window, cx| {
                        this.record_language_caret_key();
                        this.editor_command(ActionId::$id, window, cx);
                    }))
                } else {
                    element.on_action(cx.listener(|this, _: &actions::$id, window, cx| {
                        this.editor_command(ActionId::$id, window, cx);
                    }))
                };
            })*
            element
        }
        fn command(id: ActionId) -> Option<Command> {
            match id { $(ActionId::$id => Some($command),)* _ => None }
        }
    }
}
commands! {
    LastEditLocation => Command::LastEdit,
    ReindentLines => Command::Syntax(SyntaxCommand::ReindentLines),
    ToggleComment => Command::Syntax(SyntaxCommand::ToggleComment),
    Fold => Command::Syntax(SyntaxCommand::Fold),
    Unfold => Command::Unfold,
    FoldAll => Command::FoldAll,
    UnfoldAll => Command::UnfoldAll,
    ToggleBlockComment => Command::Syntax(SyntaxCommand::ToggleBlockComment),
    MoveToMatchingBracket => Command::Syntax(SyntaxCommand::MoveToMatchingBracket),
    MoveToBlockStart => Command::Syntax(SyntaxCommand::MoveToBlockStart),
    MoveToBlockEnd => Command::Syntax(SyntaxCommand::MoveToBlockEnd),
    ExpandSelection => Command::Syntax(SyntaxCommand::ExpandSelection),
    ShrinkSelection => Command::Syntax(SyntaxCommand::ShrinkSelection),
    MoveLineUp => Command::Lines(LineCommand::MoveUp),
    MoveLineDown => Command::Lines(LineCommand::MoveDown),
    DuplicateLine => Command::Lines(LineCommand::Duplicate),
    DeleteLine => Command::Lines(LineCommand::Delete),
    NewLineBelow => Command::Lines(LineCommand::NewBelow),
    NewLineAbove => Command::Lines(LineCommand::NewAbove),
    CopyReference => Command::CopyReference,
    SelectNextOccurrence => Command::Occurrences(ActionId::SelectNextOccurrence),
    SelectAllOccurrences => Command::Occurrences(ActionId::SelectAllOccurrences),
    UnselectLastOccurrence => Command::Occurrences(ActionId::UnselectLastOccurrence),
    SkipOccurrence => Command::Occurrences(ActionId::SkipOccurrence),
    CollapseSelections => Command::Carets(ActionId::CollapseSelections),
    AddCaretAbove => Command::Carets(ActionId::AddCaretAbove),
    AddCaretBelow => Command::Carets(ActionId::AddCaretBelow),
    AddCaretsToLineEnds => Command::Carets(ActionId::AddCaretsToLineEnds),
    MoveLeft => Command::Move(Movement::Left, false),
    SelectLeft => Command::Move(Movement::Left, true),
    MoveRight => Command::Move(Movement::Right, false),
    SelectRight => Command::Move(Movement::Right, true),
    MoveUp => Command::Move(Movement::Up, false),
    SelectUp => Command::Move(Movement::Up, true),
    MoveDown => Command::Move(Movement::Down, false),
    SelectDown => Command::Move(Movement::Down, true),
    MoveWordLeft => Command::Move(Movement::WordLeft, false),
    SelectWordLeft => Command::Move(Movement::WordLeft, true),
    MoveWordRight => Command::Move(Movement::WordRight, false),
    SelectWordRight => Command::Move(Movement::WordRight, true),
    MoveToLineStart => Command::Move(Movement::LineStart, false),
    SelectToLineStart => Command::Move(Movement::LineStart, true),
    MoveToLineEnd => Command::Move(Movement::LineEnd, false),
    SelectToLineEnd => Command::Move(Movement::LineEnd, true),
    MoveToDocumentStart => Command::Move(Movement::DocumentStart, false),
    SelectToDocumentStart => Command::Move(Movement::DocumentStart, true),
    MoveToDocumentEnd => Command::Move(Movement::DocumentEnd, false),
    SelectToDocumentEnd => Command::Move(Movement::DocumentEnd, true),
    DeleteLeft => Command::Edit(EditCommand::Backspace),
    DeleteRight => Command::Edit(EditCommand::Delete),
    DeleteWordLeft => Command::Edit(EditCommand::DeleteWordLeft),
    DeleteToLineStart => Command::Edit(EditCommand::DeleteToLineStart),
    InsertNewline => Command::Edit(EditCommand::Newline),
    Indent => Command::Indent(false),
    Outdent => Command::Indent(true),
}
impl Foundation {
    pub(crate) fn snippet_action(&mut self, id: ActionId, cx: &mut Context<Self>) -> bool {
        if self.composition().is_some() {
            return false;
        }
        if matches!(
            id,
            ActionId::Indent | ActionId::Outdent | ActionId::CollapseSelections
        ) {
            self.flush_pending_command(cx);
        }
        self.sync_snippet();
        if self
            .documents
            .active()
            .is_none_or(|doc| doc.snippet.is_none())
        {
            return false;
        }
        match id {
            ActionId::Indent => self.step_snippet(false, cx),
            ActionId::Outdent => self.step_snippet(true, cx),
            ActionId::CollapseSelections
                if self.diagnostic_hover_visible() || self.signature.showing.is_some() =>
            {
                self.tooltips.hide_on_input();
                self.diagnostic_hover.hide();
                self.close_signature();
                cx.notify();
                true
            }
            ActionId::CollapseSelections => self.end_snippet(cx),
            _ => false,
        }
    }

    pub(crate) fn flush_document_syntax(
        &mut self,
        document: crate::state::documents::DocumentId,
        cx: &mut Context<Self>,
    ) {
        if self.documents.active == Some(document) {
            // Lifecycle decisions retain expansion when no selection change ran.
            // Pending execution still uses the full active-window command path.
            self.flush_pending_command(cx);
            return;
        }
        let now = self.input_now();
        let Some(doc) = self.documents.get_mut(document) else {
            return;
        };
        if let Some(id) = doc.syntax.take_pending(doc.version, now, true) {
            doc.run_syntax_command(id, &self.settings, self.config_comment_paths.as_ref(), now);
            self.request_syntax(document, Vec::new(), cx);
            cx.notify();
        }
    }

    pub(crate) fn editor_command(
        &mut self,
        id: ActionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !id.spec().enabled(&self.action_context(), true) {
            return;
        }
        if self.completion_action(id, window, cx) {
            return;
        }
        if matches!(id, ActionId::ExpandSelection | ActionId::ShrinkSelection) {
            self.flush_pending_command(cx);
        } else {
            self.flush_pending_syntax(cx);
        }
        self.commit_composition();
        if id == ActionId::Fold {
            self.record_fold_intent();
        }
        if id == ActionId::LastEditLocation {
            self.focus_editor(window, cx);
        }
        if !SyntaxCommand::try_from(id).is_ok_and(SyntaxCommand::waits_for_tree)
            || !self.defer_syntax_command(id, cx)
        {
            self.run_editor_command(id, cx);
        }
        window.notify_text_input_changed(&self.focus_handle);
    }

    pub(crate) fn run_editor_command(&mut self, id: ActionId, cx: &mut Context<Self>) {
        // Eligibility was checked at dispatch. A queued command still runs if
        // a save/conflict dialog has appeared before its mutation-boundary flush.
        let Some(command) = command(id) else {
            return;
        };
        // Bindings run before capture_key_down, so this event needs its own
        // start instead of a timestamp left by the previous key-down listener.
        let start = crate::measurement::now();
        self.input.key_started = Some(start);
        crate::measurement::record(|m| m.input(start));
        self.tooltips.hide_on_input();
        self.diagnostic_hover.hide();
        self.commit_document_composition();
        match command {
            Command::LastEdit => self.navigate_location(None, cx),
            Command::Unfold => self.unfold_at_carets(cx),
            Command::FoldAll => self.fold_all(cx),
            Command::UnfoldAll => self.unfold_all(cx),
            Command::Syntax(command) => {
                let now = self.input_now();
                let mut relocated = false;
                if let Some(doc) = self
                    .documents
                    .active
                    .and_then(|id| self.documents.get_mut(id))
                {
                    let before = (command == SyntaxCommand::Fold).then(|| doc.selections.clone());
                    let changed = doc.run_syntax_command(
                        command,
                        &self.settings,
                        self.config_comment_paths.as_ref(),
                        now,
                    );
                    relocated = before.is_some_and(|before| before != doc.selections);
                    if command != SyntaxCommand::Fold {
                        doc.viewport.borrow_mut().reveal_caret = true;
                    }
                    if changed {
                        self.record_edit(start);
                    }
                }
                if relocated {
                    self.input.drag = None;
                }
                if command != SyntaxCommand::Fold || relocated {
                    self.input.goal = None;
                    self.reset_caret(cx);
                } else {
                    cx.notify();
                }
            }
            Command::Lines(command) => {
                if let Some(tx) = self.documents.active().and_then(|doc| {
                    line_transaction(doc.buffer.as_ref()?, &doc.selections, command).ok()
                }) {
                    self.apply_editor_transaction(tx, EditKind::Isolated, cx);
                }
            }
            Command::CopyReference => {
                if let Some(doc) = self.documents.active()
                    && let Some(buffer) = &doc.buffer
                {
                    let path = self
                        .project_root
                        .as_ref()
                        .and_then(|root| doc.path.strip_prefix(root).ok())
                        .unwrap_or(&doc.path);
                    let path = path.to_string_lossy().replace('\\', "/");
                    let mut references = Vec::new();
                    for (_, selection) in doc.selections.in_document_order() {
                        let reference =
                            format!("{}:{}", path, buffer.byte_to_line(selection.head) + 1);
                        if references.last() != Some(&reference) {
                            references.push(reference);
                        }
                    }
                    cx.write_to_clipboard(ClipboardItem::new_string(references.join("\n")));
                }
            }
            Command::Occurrences(id) => self.select_occurrences(id, cx),
            Command::Carets(id) => self.change_carets(id, cx),
            Command::Move(movement, extend) => {
                let movement = match (self.settings.camel_humps, movement) {
                    (true, Movement::WordLeft) => Movement::WordLeftHumps,
                    (true, Movement::WordRight) => Movement::WordRightHumps,
                    _ => movement,
                };
                if let Some(doc) = self
                    .documents
                    .active
                    .and_then(|id| self.documents.get_mut(id))
                    && let Some(buffer) = &doc.buffer
                {
                    let count = doc.selections.selections.len();
                    let goals = self.input.goal.get_or_insert_with(|| vec![None; count]);
                    if goals.len() != count {
                        *goals = vec![None; count];
                    }
                    if let Ok((selections, goals)) =
                        move_selections(buffer, &doc.selections, movement, extend, goals)
                    {
                        doc.selections = selections;
                        self.input.goal = Some(goals);
                        doc.history.break_group();
                        doc.viewport.borrow_mut().reveal_caret = true;
                    }
                }
                self.reset_caret(cx);
            }
            Command::Edit(command) => {
                let command = if self.settings.camel_humps && command == EditCommand::DeleteWordLeft
                {
                    EditCommand::DeleteWordLeftHumps
                } else {
                    command
                };
                let newline = if command == EditCommand::Newline && self.settings.auto_indent {
                    self.documents.active().and_then(|doc| {
                        crate::state::indent::newline(
                            doc.buffer.as_ref()?,
                            &doc.selections,
                            &doc.indentation(&self.settings),
                        )
                    })
                } else {
                    None
                };
                let paired = if command == EditCommand::Backspace {
                    self.documents
                        .active
                        .and_then(|id| self.documents.get_mut(id))
                        .and_then(|doc| doc.pairs.backspace(doc.buffer.as_ref()?, &doc.selections))
                } else {
                    None
                };
                if let Some(tx) = newline.or(paired) {
                    self.apply_editor_transaction(tx, EditKind::Typing, cx);
                } else {
                    self.edit(command, EditKind::Typing, cx);
                }
            }
            Command::Indent(outdent) => {
                if let Some(tx) = self
                    .documents
                    .active
                    .and_then(|id| self.documents.get_mut(id))
                    .and_then(|doc| {
                        let indentation = doc.indentation(&self.settings);
                        if !outdent
                            && let Some(tx) = doc.pairs.tab(
                                doc.buffer.as_ref()?,
                                &doc.selections,
                                indentation.size,
                                indentation.insert_spaces,
                            )
                        {
                            return Some(tx);
                        }
                        indent_transaction(
                            doc.buffer.as_ref()?,
                            &doc.selections,
                            indentation.size,
                            indentation.insert_spaces,
                            outdent,
                        )
                        .ok()
                    })
                {
                    self.apply_editor_transaction(
                        tx,
                        if outdent {
                            EditKind::Isolated
                        } else {
                            EditKind::Typing
                        },
                        cx,
                    );
                }
            }
        }
        self.input.key_started = None;
    }
    fn change_carets(&mut self, id: ActionId, cx: &mut Context<Self>) {
        use tempest_text::{Selection, SelectionSet, move_selection};
        let mut capped = false;
        let mut goal = None;
        if let Some(doc) = self
            .documents
            .active
            .and_then(|id| self.documents.get_mut(id))
            && let Some(buffer) = &doc.buffer
        {
            match id {
                ActionId::CollapseSelections => doc.selections.collapse_to_primary(),
                ActionId::AddCaretsToLineEnds => {
                    let mut lines = std::collections::BTreeSet::new();
                    for selection in &doc.selections.selections {
                        let range = selection.range();
                        lines.extend(
                            buffer.byte_to_line(range.start)..=buffer.byte_to_line(range.end),
                        );
                    }
                    let mut next = None;
                    for row in lines {
                        let end = buffer.line_to_byte(row)
                            + buffer
                                .line(row)
                                .unwrap()
                                .to_string()
                                .trim_end_matches('\n')
                                .len();
                        if let Some(set) = &mut next {
                            let set: &mut SelectionSet = set;
                            if !set.add_primary(Selection::caret(end)) {
                                capped = true;
                                break;
                            }
                        } else {
                            next = Some(SelectionSet::caret(end));
                        }
                    }
                    if let Some(next) = next {
                        doc.selections = next;
                    }
                }
                ActionId::AddCaretAbove | ActionId::AddCaretBelow => {
                    let down = id == ActionId::AddCaretBelow;
                    let movement = if down { Movement::Down } else { Movement::Up };
                    let primary = doc.selections.selections[0];
                    goal = move_selection(
                        buffer,
                        primary,
                        movement,
                        false,
                        self.input
                            .goal
                            .as_ref()
                            .and_then(|g| g.first().copied().flatten()),
                    )
                    .ok()
                    .and_then(|m| m.goal_column);
                    let outer = doc
                        .selections
                        .selections
                        .iter()
                        .map(|s| s.head)
                        .reduce(|a, b| if down { a.max(b) } else { a.min(b) })
                        .unwrap();
                    let row = buffer.byte_to_line(outer);
                    if (down && row + 1 < buffer.line_count()) || (!down && row > 0) {
                        if let Ok(moved) =
                            move_selection(buffer, Selection::caret(outer), movement, false, goal)
                        {
                            capped = !doc.selections.add_primary(moved.selection);
                        }
                    }
                }
                _ => unreachable!(),
            }
            doc.history.break_group();
            doc.viewport.borrow_mut().reveal_caret = true;
            self.input.goal = goal.map(|g| vec![Some(g); doc.selections.selections.len()]);
        }
        self.reset_caret(cx);
        if capped {
            self.note_selection_cap();
        }
    }
    pub(crate) fn occurrence_session(&self) -> Option<&crate::state::occurrences::Session> {
        let (id, version, selections, session) = self.occurrences.as_ref()?;
        let doc = self.documents.active()?;
        (doc.id == *id
            && doc.version == *version
            && doc.selections == *selections
            && self.composition().is_none())
        .then_some(session)
    }
    fn select_occurrences(&mut self, id: ActionId, cx: &mut Context<Self>) {
        use crate::state::occurrences::{Command, Session};
        let mut session = self.occurrence_session().cloned();
        let mut capped = false;
        if let Some(doc) = self
            .documents
            .active
            .and_then(|id| self.documents.get_mut(id))
            && let Some(buffer) = &doc.buffer
        {
            let first_word = session.is_none() && doc.selections.selections[0].is_empty();
            if session.is_none() {
                session = Session::start(buffer, &mut doc.selections);
            }
            if let Some(session) = &mut session {
                if id == ActionId::SelectNextOccurrence {
                    session.highlight = true;
                }
                let command = match id {
                    ActionId::SelectNextOccurrence => Command::Next,
                    ActionId::SelectAllOccurrences => Command::All,
                    ActionId::SkipOccurrence => Command::Skip,
                    ActionId::UnselectLastOccurrence => Command::Unselect,
                    _ => unreachable!(),
                };
                if !(first_word && id == ActionId::SelectNextOccurrence) {
                    capped = session.run(buffer, &mut doc.selections, command);
                }
            }
            doc.history.break_group();
            doc.viewport.borrow_mut().reveal_caret = true;
        }
        self.input.goal = None;
        self.reset_caret(cx);
        self.occurrences = session.and_then(|session| {
            self.documents
                .active()
                .map(|doc| (doc.id, doc.version, doc.selections.clone(), session))
        });
        if capped {
            self.note_selection_cap();
        }
    }
}

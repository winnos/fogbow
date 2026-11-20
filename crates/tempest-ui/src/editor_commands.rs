//! Editor actions share one registration list and the document command boundary.
use crate::{
    actions,
    foundation::Foundation,
    state::actions::{ActionContext, ActionId},
};
use gpui::*;
use tempest_text::{EditCommand, EditKind, Movement, move_selections};

enum Command {
    Move(Movement, bool),
    Edit(EditCommand<'static>),
    Indent,
}
macro_rules! commands {
    ($($id:ident => $command:expr,)*) => {
        pub(crate) fn register(mut element: Stateful<Div>, context: &ActionContext, cx: &Context<Foundation>) -> Stateful<Div> {
            $(if ActionId::$id.spec().enabled(context, true) {
                element = element.on_action(cx.listener(|this, _: &actions::$id, window, cx| this.editor_command(ActionId::$id, window, cx)));
            })*
            element
        }
        fn command(id: ActionId) -> Option<Command> {
            match id { $(ActionId::$id => Some($command),)* _ => None }
        }
    }
}
commands! {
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
    Indent => Command::Indent,
}
impl Foundation {
    pub(crate) fn editor_command(
        &mut self,
        id: ActionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !id.spec().enabled(&self.action_context(), true) {
            return;
        }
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
        self.commit_composition();
        match command {
            Command::Move(movement, extend) => {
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
            Command::Edit(command) => self.edit(command, EditKind::Typing, cx),
            Command::Indent => {
                if let Some(doc) = self.documents.active() {
                    let indentation = doc.indentation(&self.settings);
                    let text = if indentation.insert_spaces {
                        " ".repeat(indentation.size)
                    } else {
                        "\t".into()
                    };
                    self.edit(EditCommand::Insert(&text), EditKind::Typing, cx);
                }
            }
        }
        self.input.key_started = None;
        window.notify_text_input_changed(&self.focus_handle);
    }
}

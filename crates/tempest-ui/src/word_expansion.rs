//! Editor actions for cycling word candidates in place.
use crate::{
    actions,
    foundation::Foundation,
    state::{
        actions::{ActionContext, ActionId},
        documents::Document,
        word_expansion::{Direction, Limits, Session, Stamp},
    },
};
use gpui::{prelude::*, *};
use std::cmp::Reverse;
use tempest_text::EditKind;

pub(crate) fn register(
    el: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    el.when(
        ActionId::CyclicExpandWord.spec().enabled(context, true),
        |el| {
            el.on_action(
                cx.listener(|this, _: &actions::CyclicExpandWord, window, cx| {
                    this.expand_word(Direction::Forward, cx);
                    window.notify_text_input_changed(&this.focus_handle);
                }),
            )
        },
    )
    .when(
        ActionId::CyclicExpandWordBackward
            .spec()
            .enabled(context, true),
        |el| {
            el.on_action(
                cx.listener(|this, _: &actions::CyclicExpandWordBackward, window, cx| {
                    this.expand_word(Direction::Backward, cx);
                    window.notify_text_input_changed(&this.focus_handle);
                }),
            )
        },
    )
}

fn stamp(doc: &Document) -> Stamp {
    Stamp {
        document: doc.id,
        version: doc.version,
        history: doc.history.version(),
        history_break: doc.history.break_generation(),
        selections: doc.selections.clone(),
    }
}

impl Foundation {
    pub(crate) fn end_word_expansion(&mut self) {
        self.word_expansion = None;
    }

    pub(crate) fn expand_word(&mut self, direction: Direction, cx: &mut Context<Self>) {
        self.flush_pending_syntax(cx);
        if !ActionId::CyclicExpandWord
            .spec()
            .enabled(&self.action_context(), true)
        {
            return;
        }
        self.tooltips.hide_on_input();
        if self.composition().is_some() {
            self.commit_composition();
        }
        let Some(doc) = self.documents.active() else {
            return;
        };
        let Some(buffer) = &doc.buffer else { return };
        let before = stamp(doc);
        let session = self
            .word_expansion
            .take()
            .filter(|session| session.continues(&before))
            .or_else(|| {
                let mut others: Vec<_> = self
                    .documents
                    .tabs
                    .iter()
                    .filter(|other| {
                        other.id != doc.id && !other.is_diff() && other.merge().is_none()
                    })
                    .filter_map(|other| Some((other.last_activation, other.buffer.as_ref()?)))
                    .collect();
                others.sort_by_key(|(activation, _)| Reverse(*activation));
                Session::start(
                    buffer,
                    &before.selections,
                    others
                        .into_iter()
                        .map(|(_, buffer)| buffer.snapshot())
                        .collect(),
                    Limits::default(),
                )
            });
        let Some(mut session) = session else { return };
        if let Some((tx, position)) = session.next(&before.selections, direction) {
            self.apply_editor_transaction(tx, EditKind::Isolated, cx);
            if let Some(doc) = self.documents.active()
                && doc.id == before.document
                && doc.version != before.version
            {
                session.advance(position);
                session.commit(stamp(doc));
            }
        }
        self.word_expansion = Some(session);
    }
}

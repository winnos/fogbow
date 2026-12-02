//! Surround With uses the owned query and the editor's linked snippet stops.
use gpui::*;
use tempest_syntax::{SyntaxState, TreeSnapshot};
use tempest_text::{EditKind, SelectionSet};

use crate::{
    foundation::Foundation,
    owned_popup::Owned,
    refactor_gen::{List, script_language},
    state::{
        documents::{Document, DocumentId},
        popup::{Effect, Popup},
        snippet::SnippetSession,
        surround::{Targets, Wrapper, plan},
    },
    theme_adapter::ThemeAdapter,
};

pub(crate) struct Session {
    document: DocumentId,
    version: u64,
    selections: SelectionSet,
}

fn targets(doc: &Document) -> Option<(TreeSnapshot, Targets)> {
    let buffer = doc.buffer.as_ref()?;
    let language = script_language(&doc.path)?;
    let tree = match doc.syntax.tree(doc.version) {
        Some(tree) => tree.clone(),
        None if !doc.mode.language_features_enabled() => return None,
        None => SyntaxState::new(language, buffer).ok()?.snapshot(),
    };
    let is_jsx = matches!(
        language.lsp_language_id,
        "typescriptreact" | "javascriptreact"
    );
    let targets = Targets::new(buffer, &doc.selections, &tree, is_jsx);
    Some((tree, targets))
}

impl Foundation {
    pub(crate) fn open_surround_with(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.action_context().document_writable {
            return;
        }
        self.commit_document_composition();
        let Some(doc) = self.documents.active() else {
            return;
        };
        let Some((_, targets)) = targets(doc) else {
            return;
        };
        self.refactor_gen.surround = Some(Session {
            document: doc.id,
            version: doc.version,
            selections: doc.selections.clone(),
        });
        self.refactor_gen.list_bounds.set(Default::default());
        let max = cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize;
        self.open_owned_popup(
            Owned::SurroundWith,
            Popup::new(targets.rows(), max),
            window,
            cx,
        );
    }

    pub(crate) fn sync_surround_with(&mut self) {
        let Some(input) = &self.line_input else {
            return;
        };
        let popup = self.popup.as_mut().unwrap();
        let query = input.text();
        if popup.state.query() != query {
            popup.state.filter(&query);
            if let Some(row) = popup.state.selected {
                popup.scroll.scroll_to_item(row, ScrollStrategy::Top);
            }
        }
    }

    pub(crate) fn surround_with_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = event.keystroke.key.as_str();
        let popup = self.popup.as_ref().unwrap();
        if event.keystroke.modifiers == Modifiers::default()
            && self.input_composition().is_none()
            && self
                .line_input
                .as_ref()
                .is_some_and(|input| input.buffer.len_bytes() == 0)
            && let [digit @ b'0'..=b'9'] = key.as_bytes()
        {
            let index = usize::from((digit - b'0' + 9) % 10);
            if popup
                .state
                .items
                .get(index)
                .is_some_and(|item| item.enabled)
            {
                self.accept_surround_with(index, window, cx);
            }
            return true;
        }
        if !matches!(
            key,
            "up" | "down" | "pageup" | "pagedown" | "enter" | "escape" | "tab"
        ) {
            return false;
        }
        self.sync_surround_with();
        let popup = self.popup.as_mut().unwrap();
        match popup.state.key(key) {
            Effect::Move => {
                popup
                    .scroll
                    .scroll_to_item(popup.state.selected.unwrap(), ScrollStrategy::Nearest);
            }
            Effect::Accept(index) => self.accept_surround_with(index, window, cx),
            Effect::Close => {
                self.refactor_gen.surround = None;
                self.close_popup(window, cx);
            }
            Effect::None => {}
        }
        cx.notify();
        true
    }

    pub(crate) fn accept_surround_with(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.owned_popup() != Some(&Owned::SurroundWith) || self.input_composition().is_some() {
            return;
        }
        let Some(session) = self.refactor_gen.surround.take() else {
            return;
        };
        self.close_popup(window, cx);
        let Some(doc) = self.documents.active() else {
            return;
        };
        if doc.id != session.document
            || doc.version != session.version
            || doc.selections != session.selections
            || !self.action_context().document_writable
        {
            return;
        }
        let Some((tree, targets)) = targets(doc) else {
            return;
        };
        let Some(plan) = plan(
            doc.buffer.as_ref().unwrap(),
            &doc.selections,
            &tree,
            &targets,
            Wrapper::ALL[index],
            doc.indentation(&self.settings),
        ) else {
            return;
        };
        self.apply_editor_transaction(plan.transaction, EditKind::Isolated, cx);
        if let Some(doc) = self.documents.get_mut(session.document)
            && doc.version != session.version
        {
            doc.snippet = SnippetSession::start(plan.stops, &doc.selections);
        }
        window.notify_text_input_changed(&self.focus_handle);
    }

    pub(crate) fn render_surround_with(
        &self,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let session = self.refactor_gen.surround.as_ref()?;
        let anchor = session.selections.selections.first()?.head;
        self.render_refactor_gen_list(
            List {
                id: "surround-with-popup",
                anchor,
                placeholder: "Filter wrappers",
                mnemonic: Wrapper::digit,
                accept: Self::accept_surround_with,
            },
            a,
            window,
            cx,
        )
    }
}

//! Caret-anchored Generate picker.
use gpui::*;
use tempest_syntax::{SyntaxState, class_shape::in_class_body};

use crate::{
    foundation::Foundation,
    owned_popup::Owned,
    refactor_gen::{List, script_language},
    state::{
        generate::rows,
        popup::{Effect, Popup},
        test_subject::is_test_path,
    },
    theme_adapter::ThemeAdapter,
};

pub(crate) struct Session {
    anchor: usize,
}

impl Foundation {
    pub(crate) fn open_generate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_document_composition();
        let Some(doc) = self.documents.active() else {
            return;
        };
        let (Some(buffer), Some(language), Some(selection)) = (
            doc.buffer.as_ref(),
            script_language(&doc.path),
            doc.selections.selections.first(),
        ) else {
            return;
        };
        let anchor = selection.head;
        let in_class = if let Some(tree) = doc.syntax.tree(doc.version) {
            in_class_body(tree, anchor)
        } else if doc.mode.language_features_enabled() {
            SyntaxState::new(language, buffer)
                .is_ok_and(|syntax| in_class_body(&syntax.snapshot(), anchor))
        } else {
            false
        };
        let rows = rows(in_class, is_test_path(&doc.path));
        self.refactor_gen.generate = Some(Session { anchor });
        self.refactor_gen.list_bounds.set(Default::default());
        let max = cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize;
        self.open_owned_popup(Owned::Generate, Popup::new(rows, max), window, cx);
    }

    pub(crate) fn generate_key(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !matches!(
            key,
            "up" | "down" | "pageup" | "pagedown" | "enter" | "escape" | "tab"
        ) {
            return false;
        }
        self.sync_owned_popup(cx);
        let popup = self.popup.as_mut().unwrap();
        match popup.state.key(key) {
            Effect::Move => {
                popup
                    .scroll
                    .scroll_to_item(popup.state.selected.unwrap(), ScrollStrategy::Nearest);
            }
            Effect::Accept(index) => self.accept_generate(index, window, cx),
            Effect::Close => self.close_popup(window, cx),
            Effect::None => {}
        }
        cx.notify();
        true
    }

    fn accept_generate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .popup
            .as_ref()
            .and_then(|popup| popup.state.items.get(index))
            .is_some_and(|row| row.enabled)
        {
            self.close_popup(window, cx);
        }
    }

    pub(crate) fn render_generate(
        &self,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        self.render_refactor_gen_list(
            List {
                id: "generate-popup",
                anchor: self.refactor_gen.generate.as_ref()?.anchor,
                placeholder: "Filter generation actions",
                mnemonic: |_| None,
                accept: Self::accept_generate,
            },
            a,
            window,
            cx,
        )
    }
}

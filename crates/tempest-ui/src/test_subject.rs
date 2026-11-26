use std::time::Duration;

use gpui::{Context, Window};

use crate::{
    foundation::Foundation,
    state::{
        actions::ActionId,
        documents::Document,
        test_subject::{counterparts, is_script_path},
    },
};

impl Foundation {
    fn test_subject_document(&self) -> Option<&Document> {
        self.documents
            .active()
            .filter(|doc| doc.file.is_some() && doc.view.is_none() && is_script_path(&doc.path))
    }

    pub(crate) fn can_go_to_test_or_subject(&self) -> bool {
        self.canonical_file_operation_root.is_some() && self.test_subject_document().is_some()
    }

    pub(crate) fn go_to_test_or_subject(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(root), Some(doc)) = (
            self.canonical_file_operation_root.clone(),
            self.test_subject_document(),
        ) else {
            return;
        };
        let (id, activation, path) = (doc.id, doc.last_activation, doc.path.clone());
        let lookup = path.clone();
        let search_root = root.clone();
        let matches = cx.background_executor().spawn(async move {
            counterparts(&search_root, &lookup, |candidate| {
                candidate.canonicalize().ok().filter(|path| path.is_file())
            })
        });
        self.test_subject_notice = None;
        cx.spawn_in(window, async move |this, cx| {
            let mut matches = matches.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.canonical_file_operation_root.as_ref() != Some(&root)
                    || this.test_subject_document().is_none_or(|doc| {
                        doc.id != id || doc.last_activation != activation || doc.path != path
                    })
                    || !ActionId::GoToTestOrSubject
                        .spec()
                        .enabled(&this.action_context(), true)
                {
                    return;
                }
                match matches.len() {
                    0 => {
                        let timer = cx.background_executor().timer(Duration::from_secs(4));
                        let dismiss = cx.spawn(async move |this, cx| {
                            timer.await;
                            let _ = this.update(cx, |this, cx| {
                                this.test_subject_notice = None;
                                cx.notify();
                            });
                        });
                        this.test_subject_notice = Some((activation, dismiss));
                        cx.notify();
                    }
                    1 => {
                        this.cancel_tree_edit(cx);
                        this.focus_editor(window, cx);
                        this.open_document(matches.remove(0), cx);
                    }
                    _ => this.open_test_subject_popup(matches, window, cx),
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn test_subject_status(&self) -> Option<&'static str> {
        let (activation, _) = self.test_subject_notice.as_ref()?;
        self.documents
            .active()
            .is_some_and(|doc| doc.last_activation == *activation)
            .then_some("No matching test or subject found")
    }
}

//! Async disk operations publish results back into the document state.
use crate::{
    foundation::Foundation,
    state::{
        dialog::{Choice, Dialog},
        documents::{CloseDecision, DocumentId},
    },
};
use gpui::Context;
use std::path::PathBuf;
impl Foundation {
    pub fn open_document(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.break_edit_run();
        let Some(request) = self.documents.request_open(path, None) else {
            self.ensure_active_tab_visible();
            cx.notify();
            return;
        };
        self.ensure_active_tab_visible();
        let requested = crate::measurement::now();
        crate::measurement::record(|m| {
            m.files.push(crate::state::measurement::FileTiming {
                document: request.id,
                path: request.path.to_string_lossy().into_owned(),
                requested,
                text: None,
                coloured: None,
            })
        });
        let task = cx.background_executor().spawn(async move {
            tempest_project::open_file_with_limit(
                request.path,
                crate::state::file_policy::FILE_THRESHOLDS.max_file_bytes,
            )
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Err(tempest_project::OpenError::TooLarge { size_bytes, .. }) = result {
                    let name = this.documents.get(request.id).map(|d| d.name());
                    this.documents.close(request.id);
                    if let Some(name) = name {
                        this.dialog = Some(Dialog::notice(
                            format!("\"{name}\" is too large to open"),
                            format!(
                                "{} MB. Tempest opens files up to {} MB.",
                                size_bytes.div_ceil(1_000_000),
                                crate::state::file_policy::FILE_THRESHOLDS.max_file_bytes
                                    / 1_000_000
                            ),
                        ));
                    }
                } else {
                    let result = result.map_err(|error| error.to_string());
                    let error = result.as_ref().err().cloned();
                    this.documents.complete_open(request.id, result);
                    if let Some(error) = error {
                        this.dialog = Some(Dialog::notice("Could not open file".into(), error));
                    }
                }
                this.ensure_active_tab_visible();
                this.advance_document_scene(cx);
                this.request_syntax(request.id, Vec::new(), cx);
                this.sync_language_server(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    pub fn documents_ready(&self) -> bool {
        self.documents
            .tabs
            .iter()
            .all(|doc| doc.buffer.is_some() && doc.error.is_none())
    }
    pub fn open_document_ids(&self) -> Vec<DocumentId> {
        self.documents.tabs.iter().map(|doc| doc.id).collect()
    }
    pub fn close_document(&mut self, id: DocumentId, cx: &mut Context<Self>) {
        self.commit_composition();
        if self.dialog.is_some() {
            return;
        }
        self.sync_language_server(cx);
        if let CloseDecision::Ask(id) = self.documents.request_close(id) {
            let doc = self.documents.get(id).unwrap();
            let path = doc
                .path
                .strip_prefix(self.project_root.as_ref().unwrap_or(&doc.path))
                .unwrap_or(&doc.path)
                .to_string_lossy()
                .into_owned();
            self.dialog = Some(Dialog::dirty(id, &doc.name(), path));
            self.tooltips.hide_on_input();
        }
        self.ensure_active_tab_visible();
        cx.notify();
    }
    pub(crate) fn respond_dialog(&mut self, choice: Choice, cx: &mut Context<Self>) {
        if self.dialog.as_ref().is_some_and(|d| d.busy) {
            return;
        }
        if self.trust_dialog_visible() {
            self.answer_folder_trust(choice == Choice::Trust, cx);
            return;
        }
        let id = self.dialog.as_ref().and_then(|d| d.document);
        match (id, choice) {
            (Some(id), Choice::DontSave) => {
                self.sync_language_server(cx);
                self.documents.close(id);
                self.dialog = None;
            }
            (Some(id), Choice::Save) => {
                self.save_document_for_close(id, cx);
            }
            _ => self.dialog = None,
        }
        self.ensure_active_tab_visible();
        self.reset_caret(cx);
        cx.notify();
    }
    fn save_document_for_close(&mut self, id: DocumentId, cx: &mut Context<Self>) {
        let Some(doc) = self.documents.get_mut(id) else {
            return;
        };
        if doc.read_only_reason.is_some() {
            return;
        }
        let Some(mut disk) = doc.file.take() else {
            return;
        };
        let Some(buffer) = doc.buffer.as_ref().map(|b| b.snapshot()) else {
            return;
        };
        let version = doc.history.version();
        doc.history.break_group();
        if let Some(dialog) = &mut self.dialog {
            dialog.busy = true;
        }
        let task = cx.background_executor().spawn(async move {
            match disk.save(&buffer, false) {
                Ok(_) => Ok(disk),
                Err(error) => Err((disk, error)),
            }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match this.documents.complete_save(id, version, result) {
                    Ok(true) => {
                        this.language_server_saved(id, cx);
                        this.documents.close(id);
                        this.dialog = None;
                    }
                    Ok(false) => {
                        this.language_server_saved(id, cx);
                        this.dialog = None;
                    }
                    Err(error) => {
                        this.dialog = Some(Dialog::notice("Could not save file".into(), error))
                    }
                };
                this.ensure_active_tab_visible();
                cx.notify();
            });
        })
        .detach();
    }
    pub fn arrange_documents(&mut self, dirty_close: bool, cx: &mut Context<Self>) {
        self.document_scene = Some(dirty_close);
        self.document_scene_ready = false;
        if let Some(root) = self.project_root.clone() {
            for path in ["src/session/store.ts", "src/view.tsx", "bad-utf8.ts"] {
                self.open_document(root.join(path), cx);
            }
        }
        self.advance_document_scene(cx);
    }
    pub(crate) fn advance_document_scene(&mut self, cx: &mut Context<Self>) {
        let Some(close) = self.document_scene else {
            return;
        };
        if self.documents.tabs.len() != 3 || self.documents.tabs.iter().any(|d| d.buffer.is_none())
        {
            return;
        }
        if self.document_scene_ready {
            return;
        }
        let id = self.documents.tabs[0].id;
        let doc = self.documents.get_mut(id).unwrap();
        use tempest_text::{Change, EditKind, Selection, SelectionSet, Transaction};
        let selection = doc.selections.clone();
        let buffer = doc.buffer.as_ref().unwrap();
        let end = buffer.len_bytes();
        let after = buffer
            .line(27)
            .and_then(|line| {
                line.to_string().find("session").map(|column| {
                    let start = buffer.line_to_byte(27) + column;
                    SelectionSet {
                        selections: vec![Selection {
                            anchor: start,
                            head: start + "session".len(),
                        }],
                    }
                })
            })
            .unwrap_or_else(|| SelectionSet::caret(0));
        doc.apply(
            &Transaction::new(vec![Change::new(end..end, " ")], selection, after),
            EditKind::Isolated,
            std::time::Duration::ZERO,
        )
        .expect("scene transaction");
        self.documents.switch(id);
        self.sync_language_server(cx);
        self.ensure_active_tab_visible();
        self.document_scene_ready = true;
        if close {
            self.close_document(id, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{foundation::Foundation, state::theme::Appearance, theme_adapter::ThemeAdapter};
    use gpui::TestAppContext;
    #[gpui::test]
    fn main_scene_selects_session_on_line_28_through_the_document_transaction(
        cx: &mut TestAppContext,
    ) {
        let temp = tempfile::Builder::new()
            .prefix("Dự án thử ")
            .tempdir()
            .unwrap();
        std::fs::create_dir_all(temp.path().join("src/session")).unwrap();
        std::fs::write(
            temp.path().join("src/session/store.ts"),
            include_str!("../../../fixtures/ts-sample/src/session/store.ts"),
        )
        .unwrap();
        std::fs::write(temp.path().join("src/view.tsx"), "view").unwrap();
        std::fs::write(temp.path().join("bad-utf8.ts"), [255]).unwrap();
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
        });
        let window = cx.add_window(|window, cx| {
            let mut view = Foundation::new(window, cx);
            view.open_project(temp.path().into(), cx);
            view.arrange_documents(false, cx);
            view
        });
        cx.run_until_parked();
        window.root(cx).unwrap().read_with(cx, |view, _| {
            let doc = view.documents.active().unwrap();
            let buffer = doc.buffer.as_ref().unwrap();
            let selection = doc.selections.selections[0];
            assert_eq!(buffer.byte_to_line(selection.head), 27);
            assert_eq!(
                buffer.slice(selection.range()).unwrap().to_string(),
                "session"
            );
            assert!(doc.dirty);
            assert_eq!(doc.version, 1);
        });
        window.root(cx).unwrap().update(cx, |view, _| {
            // Force the ordinary blink into its off phase, independent of wall time.
            view.input.epoch = std::time::Instant::now() - std::time::Duration::from_millis(700);
        });
        window.root(cx).unwrap().read_with(cx, |view, cx| {
            assert!(
                view.caret_visible(cx),
                "the arranged scene pins the caret during blink-off"
            );
        });
    }
}

#[cfg(test)]
mod size_tests {
    use crate::{
        foundation::Foundation,
        state::{dialog::Choice, theme::Appearance},
        theme_adapter::ThemeAdapter,
    };
    use gpui::{TestAppContext, VisualTestContext};
    #[gpui::test]
    fn refused_file_leaves_no_tab_and_uses_the_shared_info_dialog(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("giant.js");
        std::fs::File::create(&path)
            .unwrap()
            .set_len(crate::state::file_policy::FILE_THRESHOLDS.max_file_bytes + 1)
            .unwrap();
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
        });
        let window = cx.add_window(|window, cx| {
            let mut view = Foundation::new(window, cx);
            view.open_document(path, cx);
            view
        });
        let owner = window.root(cx).unwrap();
        cx.run_until_parked();
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        owner.update(&mut visual, |view, _| {
            assert!(view.documents.tabs.is_empty());
            let dialog = view.dialog.as_mut().unwrap();
            assert_eq!(dialog.title, "\"giant.js\" is too large to open");
            assert_eq!(dialog.body, "257 MB. Tempest opens files up to 256 MB.");
            assert_eq!(dialog.glyph, "icons/info.svg");
            assert_eq!(dialog.buttons.len(), 1);
            assert_eq!(dialog.key("enter", false, false), Some(Choice::Ok));
            assert_eq!(dialog.key("escape", false, false), Some(Choice::Ok));
        });
        visual.simulate_keystrokes("escape");
        visual.run_until_parked();
        owner.read_with(&visual, |view, _| assert!(view.dialog.is_none()));
    }
}

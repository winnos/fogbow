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
            tempest_project::open_file(request.path).map_err(|e| e.to_string())
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let error = result.as_ref().err().cloned();
                this.documents.complete_open(request.id, result);
                if let Some(error) = error {
                    this.dialog = Some(Dialog::notice("Could not open file".into(), error));
                }
                this.ensure_active_tab_visible();
                this.advance_document_scene(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    pub fn close_document(&mut self, id: DocumentId, cx: &mut Context<Self>) {
        if self.dialog.is_some() {
            return;
        }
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
        let id = self.dialog.as_ref().and_then(|d| d.document);
        match (id, choice) {
            (Some(id), Choice::DontSave) => {
                self.documents.close(id);
                self.dialog = None;
            }
            (Some(id), Choice::Save) => {
                self.save_document_for_close(id, cx);
            }
            _ => self.dialog = None,
        }
        self.ensure_active_tab_visible();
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
        let version = doc.version;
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
                        this.documents.close(id);
                        this.dialog = None;
                    }
                    Ok(false) => this.dialog = None,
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
        use tempest_text::{Change, EditKind, SelectionSet, Transaction};
        let selection = doc.selections.clone();
        let end = doc.buffer.as_ref().unwrap().len_bytes();
        doc.apply(
            &Transaction::new(
                vec![Change::new(end..end, " ")],
                selection,
                SelectionSet::caret(0),
            ),
            EditKind::Isolated,
            std::time::Duration::ZERO,
        )
        .expect("scene transaction");
        self.documents.switch(id);
        self.ensure_active_tab_visible();
        self.document_scene_ready = true;
        if close {
            self.close_document(id, cx);
        }
    }
}

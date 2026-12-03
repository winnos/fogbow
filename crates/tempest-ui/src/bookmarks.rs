use std::{
    io,
    path::{Path, PathBuf},
};

use gpui::{Context, Div, Stateful, prelude::*};
use tempest_bookmarks::{BookmarkError, BookmarkStore, Mnemonic, NewBookmark, Target};
use tempest_text::Buffer;

use crate::{
    actions,
    foundation::Foundation,
    state::{
        actions::{ActionContext, ActionId},
        bookmarks::{self, Positions},
        dialog::Dialog,
        documents::DocumentId,
    },
};

pub(crate) fn register(
    el: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    el.when(
        ActionId::ToggleBookmark.spec().enabled(context, true) || file_bookmark_enabled(context),
        |el| {
            el.on_action(cx.listener(|this, _: &actions::ToggleBookmark, _, cx| {
                if let Some(path) = this.file_bookmark_target(cx) {
                    this.update_file_bookmark(&path, None, cx);
                } else {
                    this.toggle_line_bookmark(cx);
                }
            }))
        },
    )
}

pub(crate) fn file_bookmark_enabled(context: &ActionContext) -> bool {
    context.bookmark_file_target
        && !context.dialog_open
        && !context.popup_open
        && !context.text_field_target
}

impl Foundation {
    pub(crate) fn open_bookmarks(&mut self, root: &Path) {
        self.bookmark_discards.clear();
        self.bookmarks_window = Default::default();
        self.bookmarks = self.config_directory.as_deref().and_then(|directory| {
            match BookmarkStore::open(directory, root) {
                Ok(store) => Some(store),
                Err(error) => {
                    log::warn!("Could not open bookmarks: {error}");
                    None
                }
            }
        });
        self.reconcile_open_bookmarks();
    }

    pub(crate) fn file_bookmark_target(&self, cx: &gpui::App) -> Option<PathBuf> {
        self.bookmarks.as_ref()?;
        if let Some(target) = &self.menu_target {
            return (!target.folder
                && !self
                    .project
                    .as_ref()?
                    .read(cx)
                    .is_ignored(&target.path, false))
            .then(|| target.path.clone());
        }
        self.selected_tree_file(cx)
    }

    pub(crate) fn update_file_bookmark(
        &mut self,
        path: &Path,
        mnemonic: Option<Mnemonic>,
        cx: &mut Context<Self>,
    ) {
        use crate::state::bookmark_picker::{Choice, choice};

        if self.menu_target.is_some() {
            self.clear_menu(cx);
        }
        let Some(store) = &mut self.bookmarks else {
            return;
        };
        let existing = store
            .in_file(path)
            .into_iter()
            .find(|mark| mark.target == Target::File);
        let result = match choice(existing, mnemonic) {
            Choice::Remove => store.remove(existing.unwrap().id),
            Choice::Reassign => store.set_mnemonic(existing.unwrap().id, mnemonic, true),
            Choice::Add => store
                .add(NewBookmark {
                    path,
                    target: Target::File,
                    text: None,
                    mnemonic,
                    description: "",
                    replace: mnemonic.is_some(),
                })
                .map(drop),
        };
        if let Err(error) = &result {
            self.replace_dialog(Some(Dialog::notice(
                "Could not toggle bookmark".into(),
                error.to_string(),
            )));
        }
        self.handle_bookmark_result(result);
        cx.notify();
    }

    pub(crate) fn bookmark_target(&self) -> Option<DocumentId> {
        let doc = self.documents.active()?;
        let root = self.canonical_file_operation_root.as_deref()?;
        (self.bookmarks.is_some()
            && doc.buffer.is_some()
            && doc.valid_utf8
            && !doc.is_diff()
            && doc.merge().is_none()
            && !self.active_document_is_trashing()
            && doc.key()?.path().starts_with(root))
        .then_some(doc.id)
    }

    fn toggle_line_bookmark(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.bookmark_target() else {
            return;
        };
        self.commit_composition();
        self.flush_document_syntax(id, cx);
        self.sync_bookmarks(cx);
        let doc = self.documents.get(id).unwrap();
        let buffer = doc.buffer.as_ref().unwrap();
        let row = buffer.byte_to_line(doc.selections.selections[0].head);
        self.update_line_bookmark(id, row, None, cx);
    }

    pub(crate) fn update_line_bookmark(
        &mut self,
        id: DocumentId,
        row: usize,
        mnemonic: Option<Mnemonic>,
        cx: &mut Context<Self>,
    ) {
        use crate::state::bookmark_picker::{Choice, choice};

        let doc = self.documents.get_mut(id).unwrap();
        let buffer = doc.buffer.as_ref().unwrap();
        let store = self.bookmarks.as_mut().unwrap();
        let existing = store
            .in_file(&doc.path)
            .into_iter()
            .find(|bookmark| bookmark.target == Target::Line(row));
        let result = match choice(existing, mnemonic) {
            Choice::Remove => store.remove(existing.unwrap().id),
            Choice::Reassign => store.set_mnemonic(existing.unwrap().id, mnemonic, true),
            Choice::Add => store
                .add(NewBookmark {
                    path: &doc.path,
                    target: Target::Line(row),
                    text: Some(&buffer.to_string()),
                    mnemonic,
                    description: "",
                    replace: mnemonic.is_some(),
                })
                .map(drop),
        };
        match result {
            Ok(()) => {
                doc.bookmark_edits = store
                    .in_file(&doc.path)
                    .into_iter()
                    .any(|bookmark| matches!(bookmark.target, Target::Line(_)))
                    .then(Vec::new);
            }
            Err(error) => {
                if matches!(error, BookmarkError::ActiveSetChanged) {
                    self.reconcile_open_bookmarks();
                }
                self.replace_dialog(Some(Dialog::notice(
                    "Could not toggle bookmark".into(),
                    error.to_string(),
                )));
            }
        }
        cx.notify();
    }

    pub(crate) fn sync_bookmarks(&mut self, cx: &mut Context<Self>) {
        let closes = std::mem::take(&mut self.documents.bookmark_closes);
        let Some(store) = &mut self.bookmarks else {
            return;
        };
        for doc in &mut self.documents.tabs {
            if let Some(edits) = &mut doc.bookmark_edits
                && !edits.is_empty()
            {
                store.apply_edits(&doc.path, edits);
                edits.clear();
            }
        }
        for closed in closes {
            self.bookmark_discards.remove(&closed.path);
            let Some((store, root)) = self
                .bookmarks
                .as_mut()
                .zip(self.canonical_file_operation_root.as_deref())
            else {
                continue;
            };
            let Ok(relative) = closed.path.strip_prefix(root) else {
                continue;
            };
            if bookmarks::lines(store, relative).next().is_none() {
                continue;
            }
            if let Some(buffer) = closed.clean {
                store.apply_edits(relative, &closed.edits);
                let result = store.sync(relative, &buffer.to_string());
                self.handle_bookmark_result(result);
            } else {
                let path = closed.path.clone();
                let task = cx.background_executor().spawn(async move {
                    let text = std::fs::read_to_string(&closed.path);
                    (closed.path, text)
                });
                let discard = cx.spawn(async move |this, cx| {
                    let (path, text) = task.await;
                    let _ = this.update(cx, |this, cx| {
                        this.bookmark_discards.remove(&path);
                        match text {
                            Ok(text) => {
                                if let Some(store) = &mut this.bookmarks {
                                    let result = store.reconcile(&path, &text);
                                    this.handle_bookmark_result(result);
                                    cx.notify();
                                }
                            }
                            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                            Err(error) => {
                                log::warn!("Could not read a closed bookmarked file: {error}")
                            }
                        }
                    });
                });
                self.bookmark_discards.insert(path, discard);
            }
        }
    }

    pub(crate) fn reconcile_document_bookmarks(&mut self, id: DocumentId) {
        if let Some(doc) = self.documents.get(id) {
            self.bookmark_discards.remove(&doc.path);
        }
        let result = self.reconcile_bookmarks(id);
        self.handle_bookmark_result(result);
    }

    fn reconcile_bookmarks(&mut self, id: DocumentId) -> Result<(), BookmarkError> {
        let Some(doc) = self.documents.get_mut(id) else {
            return Ok(());
        };
        doc.bookmark_edits = None;
        let (Some(store), Some(root), Some(buffer)) = (
            self.bookmarks.as_mut(),
            self.canonical_file_operation_root.as_deref(),
            doc.buffer.as_ref(),
        ) else {
            return Ok(());
        };
        if doc.valid_utf8
            && let Some(key) = doc.key()
            && let Ok(relative) = key.path().strip_prefix(root)
            && bookmarks::lines(store, relative).next().is_some()
        {
            store.reconcile(relative, &buffer.to_string())?;
            doc.bookmark_edits = Some(Vec::new());
        }
        Ok(())
    }

    fn reconcile_open_bookmarks(&mut self) {
        for id in self.open_document_ids() {
            if let Err(error) = self.reconcile_bookmarks(id) {
                log::warn!("Could not reconcile bookmarks: {error}");
            }
        }
    }

    pub(crate) fn bookmark_save_positions(&mut self, id: DocumentId) -> Positions {
        let Some(doc) = self.documents.get_mut(id) else {
            return Vec::new();
        };
        let (Some(store), Some(edits), Some(relative)) = (
            self.bookmarks.as_mut(),
            doc.bookmark_edits.as_mut(),
            self.canonical_file_operation_root
                .as_deref()
                .and_then(|root| doc.path.strip_prefix(root).ok()),
        ) else {
            return Vec::new();
        };
        if !edits.is_empty() {
            store.apply_edits(&doc.path, edits);
            edits.clear();
        }
        bookmarks::lines(store, relative)
            .filter_map(|bookmark| match bookmark.target {
                Target::Line(row) => Some((bookmark.id, row)),
                Target::File => None,
            })
            .collect()
    }

    pub(crate) fn save_bookmarks(
        &mut self,
        id: DocumentId,
        clean: bool,
        saved: &Buffer,
        positions: Positions,
    ) {
        if clean && self.bookmark_save_positions(id).is_empty() || !clean && positions.is_empty() {
            return;
        }
        let Some((store, doc)) = self.bookmarks.as_mut().zip(self.documents.get(id)) else {
            return;
        };
        let text = saved.to_string();
        let result = if clean {
            store.sync(&doc.path, &text)
        } else {
            store.sync_saved(&doc.path, &text, &positions)
        };
        self.handle_bookmark_result(result);
    }

    pub(crate) fn move_bookmarks(&mut self, from: &Path, to: &Path) {
        let Some(root) = self.canonical_file_operation_root.as_deref() else {
            return;
        };
        let Ok(relative) = from.strip_prefix(root) else {
            return;
        };
        let Some(store) = &mut self.bookmarks else {
            return;
        };
        if store
            .bookmarks()
            .iter()
            .any(|bookmark| bookmark.path.starts_with(relative))
        {
            let mut result = store.move_path(from, to);
            if matches!(result, Err(BookmarkError::ActiveSetChanged)) {
                result = store.move_path(from, to);
                self.reconcile_open_bookmarks();
            }
            self.handle_bookmark_result(result);
        }
    }

    pub(crate) fn handle_bookmark_result(&mut self, result: Result<(), BookmarkError>) {
        if let Err(error) = result {
            // A failed mutation adopts the persisted active set before returning this error.
            if matches!(error, BookmarkError::ActiveSetChanged) {
                self.reconcile_open_bookmarks();
            }
            log::warn!("Could not update bookmarks: {error}");
        }
    }
}

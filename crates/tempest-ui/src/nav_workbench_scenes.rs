use std::path::Path;

use gpui::{Context, Window};
use tempest_bookmarks::{Mnemonic, NewBookmark, Target};

use crate::{
    foundation::Foundation,
    owned_popup::Owned,
    state::{actions::ActionId, documents::Document, scenes::NavWorkbenchScene},
};

const BOOKMARKS_FILE: &str = "src/nav-workbench/bookmarks.ts";
const BOOKMARK_ROWS: [(usize, &str); 2] = [(0, "Label formatting"), (7, "Greeting text")];
const BREAKPOINT_ROW: usize = 6;
const BOOKMARK_MNEMONICS: [char; 2] = ['3', 'A'];

impl Foundation {
    pub fn arrange_nav_workbench_scene(
        &mut self,
        kind: NavWorkbenchScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match kind {
            NavWorkbenchScene::BookmarksGutter => self.arrange_bookmarks_gutter(window, cx),
            NavWorkbenchScene::BookmarksMnemonicPicker | NavWorkbenchScene::BookmarksPopup => {
                self.arrange_bookmark_popup_scene(kind, window, cx);
            }
        }
    }

    pub fn nav_workbench_scene_ready(&self, kind: NavWorkbenchScene) -> bool {
        match kind {
            NavWorkbenchScene::BookmarksGutter => {
                self.bookmarks_gutter_document().is_some_and(|doc| {
                    self.documents_ready()
                        && self.active_syntax_ready()
                        && doc.bookmark_edits.is_some()
                        && BOOKMARK_ROWS.iter().all(|(row, _)| {
                            doc.viewport
                                .borrow()
                                .visible
                                .contains(&doc.folds.map().to_display(*row))
                        })
                        && doc.folds.header(0).is_some()
                        && doc.breakpoints.at(BREAKPOINT_ROW).is_some()
                        && self.bookmarks.as_ref().is_some_and(|store| {
                            let bookmarks = store.in_file(Path::new(BOOKMARKS_FILE));
                            BOOKMARK_ROWS.iter().all(|(row, description)| {
                                bookmarks.iter().any(|bookmark| {
                                    bookmark.target == Target::Line(*row)
                                        && bookmark.description == *description
                                })
                            })
                        })
                })
            }
            NavWorkbenchScene::BookmarksMnemonicPicker => matches!(
                self.owned_popup(),
                Some(Owned::BookmarkMnemonic { grid, .. })
                    if grid.used.iter().flatten().count() == BOOKMARK_ROWS.len()
            ),
            NavWorkbenchScene::BookmarksPopup => matches!(
                self.owned_popup(),
                Some(Owned::ShowBookmarks(bookmarks)) if bookmarks.len() == BOOKMARK_ROWS.len()
            ),
        }
    }

    fn bookmarks_gutter_document(&self) -> Option<&Document> {
        let path = self.project_root.as_ref()?.join(BOOKMARKS_FILE);
        self.documents
            .active()
            .filter(|doc| doc.matches_file_path(&path))
    }

    fn arrange_bookmarks_gutter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = self.bookmarks_gutter_document() else {
            if let Some(root) = &self.project_root {
                self.open_document(root.join(BOOKMARKS_FILE), cx);
            }
            return;
        };
        let Some(buffer) = &doc.buffer else { return };
        if !self.active_syntax_ready()
            || doc.syntax.tree(doc.version).is_none()
            || self.input.bounds.is_none_or(|(id, _)| id != doc.id)
        {
            return;
        }
        let id = doc.id;
        let caret = buffer.line_to_byte(10);
        let needs_fold = doc.folds.header(0).is_none();
        let text = buffer.to_string();
        let Some(store) = &mut self.bookmarks else {
            return;
        };
        let path = Path::new(BOOKMARKS_FILE);
        for (row, description) in BOOKMARK_ROWS {
            if !store
                .in_file(path)
                .iter()
                .any(|bookmark| bookmark.target == Target::Line(row))
            {
                store
                    .add(NewBookmark {
                        path,
                        target: Target::Line(row),
                        text: Some(&text),
                        mnemonic: None,
                        description,
                        replace: false,
                    })
                    .expect("add the bookmark gutter scene mark");
            }
        }
        self.reconcile_document_bookmarks(id);
        let breakpoints = &mut self.documents.get_mut(id).unwrap().breakpoints;
        if breakpoints.at(BREAKPOINT_ROW).is_none() {
            breakpoints.toggle(BREAKPOINT_ROW);
        }
        self.focus_editor(window, cx);
        if needs_fold {
            self.select_at(0, false, false, cx);
            self.editor_command(ActionId::Fold, window, cx);
        }
        self.select_at(caret, false, false, cx);
        self.hold_scene_caret(cx);
        cx.notify();
    }

    fn arrange_bookmark_popup_scene(
        &mut self,
        kind: NavWorkbenchScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.arrange_bookmarks_gutter(window, cx);
        if !self.nav_workbench_scene_ready(NavWorkbenchScene::BookmarksGutter) {
            return;
        }
        let store = self.bookmarks.as_mut().unwrap();
        for ((row, _), key) in BOOKMARK_ROWS.into_iter().zip(BOOKMARK_MNEMONICS) {
            let mark = store
                .in_file(Path::new(BOOKMARKS_FILE))
                .into_iter()
                .find(|bookmark| bookmark.target == Target::Line(row))
                .unwrap();
            store
                .set_mnemonic(mark.id, Mnemonic::new(key), false)
                .expect("set the scene mnemonic");
        }
        if kind == NavWorkbenchScene::BookmarksMnemonicPicker {
            let offset = self
                .bookmarks_gutter_document()
                .unwrap()
                .buffer
                .as_ref()
                .unwrap()
                .line_to_byte(BOOKMARK_ROWS[1].0);
            self.select_at(offset, false, false, cx);
            self.open_bookmark_mnemonic(window, cx);
        } else {
            self.open_show_bookmarks(window, cx);
        }
    }
}

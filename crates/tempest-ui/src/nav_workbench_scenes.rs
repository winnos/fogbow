use std::path::Path;

use gpui::{Context, Window};
use tempest_bookmarks::{NewBookmark, Target};

use crate::{
    foundation::Foundation,
    state::{actions::ActionId, documents::Document, scenes::NavWorkbenchScene},
};

const BOOKMARKS_FILE: &str = "src/nav-workbench/bookmarks.ts";
const BOOKMARK_ROWS: [(usize, &str); 2] = [(0, "Label formatting"), (7, "Greeting text")];
const BREAKPOINT_ROW: usize = 6;

impl Foundation {
    pub fn arrange_nav_workbench_scene(
        &mut self,
        kind: NavWorkbenchScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match kind {
            NavWorkbenchScene::BookmarksGutter => self.arrange_bookmarks_gutter(window, cx),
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
}

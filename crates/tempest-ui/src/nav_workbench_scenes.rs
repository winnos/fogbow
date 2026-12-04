use std::path::Path;

use gpui::{App, Context, EntityInputHandler, Window};
use tempest_bookmarks::{Mnemonic, NewBookmark, Target};

use crate::{
    foundation::Foundation,
    owned_popup::Owned,
    state::{
        actions::ActionId, dock::ToolWindowId, documents::Document, scenes::NavWorkbenchScene,
        settings_dialog::Page, view_mode::ViewMode,
    },
};

const BOOKMARKS_FILE: &str = "src/nav-workbench/bookmarks.ts";
const BOOKMARK_ROWS: [(usize, &str); 2] = [(0, "Label formatting"), (7, "Greeting text")];
const BREAKPOINT_ROW: usize = 6;
const BOOKMARK_MNEMONICS: [char; 2] = ['3', 'A'];
const TODO_FILE: &str = "src/nav-workbench/todo-a.ts";
const TODO_SCENE_PATTERN: &str = r"\bNOTE\b";
const SCRATCH_MARK: &str = "tiếng";
const SCRATCH_SOURCE: &str = "const count: number = \"three\";\n\nconst doubled = [1, 2, 3].ma";
const SCRATCHES_TREE_FILES: usize = 2;
const VISION_FILE: &str = "src/nav-workbench/vision.ts";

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
            NavWorkbenchScene::BookmarksWindow | NavWorkbenchScene::BookmarksDescriptionTelex => {
                self.arrange_bookmarks_window_scene(kind, window, cx);
            }
            NavWorkbenchScene::BookmarksWindowEmpty => {
                self.show_tool_window(ToolWindowId::Bookmarks, window, cx);
            }
            NavWorkbenchScene::TodoWindow
            | NavWorkbenchScene::TodoCurrentFile
            | NavWorkbenchScene::TodoEmpty
            | NavWorkbenchScene::TodoPowerSave => self.arrange_todo_scene(kind, window, cx),
            NavWorkbenchScene::TodoSettings
            | NavWorkbenchScene::TodoSettingsTelex
            | NavWorkbenchScene::TodoSettingsInvalid => {
                self.arrange_todo_settings_scene(kind, window, cx);
            }
            NavWorkbenchScene::NavigationBar
            | NavWorkbenchScene::NavigationBarDropdown
            | NavWorkbenchScene::NavigationBarFilterTelex => {
                self.arrange_navigation_bar_scene(kind, window, cx);
            }
            NavWorkbenchScene::NavigationBarFocused => {
                self.arrange_navigation_bar_scene(NavWorkbenchScene::NavigationBar, window, cx);
                if self.navigation_bar_scene_ready(NavWorkbenchScene::NavigationBar) {
                    self.jump_to_navigation_bar(window, cx);
                    self.hold_scene_caret(cx);
                }
            }
            NavWorkbenchScene::ScratchLanguagePicker
            | NavWorkbenchScene::ScratchLanguagePickerTelex => {
                if !matches!(self.owned_popup(), Some(Owned::ScratchLanguage)) {
                    self.open_scratch_language_picker(window, cx);
                }
                if kind == NavWorkbenchScene::ScratchLanguagePickerTelex
                    && self.input_composition().is_none()
                {
                    self.replace_and_mark_text_in_range(None, SCRATCH_MARK, None, window, cx);
                    self.sync_owned_popup(cx);
                }
                self.hold_scene_caret(cx);
            }
            NavWorkbenchScene::ScratchEditor => self.arrange_scratch_editor_scene(window, cx),
            NavWorkbenchScene::ScratchesTree => self.arrange_scratches_tree_scene(window, cx),
            NavWorkbenchScene::CodeVision | NavWorkbenchScene::CodeVisionSoftWrap => {
                self.arrange_code_vision_scene(kind, window, cx);
            }
            NavWorkbenchScene::CodeVisionUsages | NavWorkbenchScene::CodeVisionImplementations => {
                self.arrange_code_vision_click_scene(kind, window, cx);
            }
            NavWorkbenchScene::CodeVisionSettings => {
                if self.settings_dialog.is_none() {
                    self.open_settings_dialog(Page::CodeVision, window, cx);
                    self.hold_scene_caret(cx);
                }
            }
            NavWorkbenchScene::ViewDistractionFree
            | NavWorkbenchScene::ViewPresentation
            | NavWorkbenchScene::ViewZen => {
                let Some(doc) = self.bookmarks_gutter_document() else {
                    if let Some(root) = &self.project_root {
                        self.open_document(root.join(BOOKMARKS_FILE), cx);
                    }
                    return;
                };
                if doc.buffer.is_none() {
                    return;
                }
                self.skip_native_view_mode();
                self.set_view_mode(scene_view_mode(kind), window, cx);
                self.hold_scene_caret(cx);
            }
            NavWorkbenchScene::QuickSwitch
            | NavWorkbenchScene::QuickSwitchTheme
            | NavWorkbenchScene::QuickSwitchViewMode
            | NavWorkbenchScene::QuickSwitchKeymap
            | NavWorkbenchScene::QuickSwitchLook
            | NavWorkbenchScene::QuickSwitchFilterTelex => {
                self.arrange_quick_switch_scene(kind, window, cx);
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
            NavWorkbenchScene::BookmarksWindow => self.bookmarks_window_scene_ready(5),
            NavWorkbenchScene::BookmarksWindowEmpty => self.bookmarks_window_scene_ready(0),
            NavWorkbenchScene::BookmarksDescriptionTelex => {
                self.bookmarks_window_scene_ready(5)
                    && matches!(self.owned_popup(), Some(Owned::BookmarkDescription(_)))
                    && self
                        .input_composition()
                        .is_some_and(|mark| mark.text == "tiếng")
            }
            NavWorkbenchScene::TodoWindow
            | NavWorkbenchScene::TodoCurrentFile
            | NavWorkbenchScene::TodoEmpty
            | NavWorkbenchScene::TodoPowerSave => self.todo_scene_ready(kind),
            NavWorkbenchScene::TodoSettings
            | NavWorkbenchScene::TodoSettingsTelex
            | NavWorkbenchScene::TodoSettingsInvalid => self.todo_settings_scene_ready(kind),
            NavWorkbenchScene::NavigationBar
            | NavWorkbenchScene::NavigationBarDropdown
            | NavWorkbenchScene::NavigationBarFilterTelex => self.navigation_bar_scene_ready(kind),
            NavWorkbenchScene::NavigationBarFocused => {
                use crate::state::navigation_bar::Target;
                let crumbs = self.navigation_crumbs();
                self.navigation_bar_scene_ready(NavWorkbenchScene::NavigationBar)
                    && self
                        .focused_navigation_crumb(crumbs.len())
                        .is_some_and(|index| matches!(crumbs[index].target, Target::File(_)))
            }
            NavWorkbenchScene::ScratchLanguagePicker
            | NavWorkbenchScene::ScratchLanguagePickerTelex => {
                matches!(self.owned_popup(), Some(Owned::ScratchLanguage))
                    && self.popup.as_ref().is_some_and(|popup| {
                        popup.state.items.len() == crate::state::scratch::languages().len()
                            && (kind != NavWorkbenchScene::ScratchLanguagePickerTelex
                                || popup.state.query() == SCRATCH_MARK
                                    && self.input_composition().is_some())
                    })
            }
            NavWorkbenchScene::ScratchEditor => {
                self.documents_ready()
                    && self.active_syntax_ready()
                    && self.language_server_settled()
                    && self.scratch_editor_scene_document().is_some_and(|doc| {
                        doc.diagnostics
                            .entries
                            .iter()
                            .any(|entry| entry.code.as_deref() == Some("2322"))
                            && doc.completion.showing.as_ref().is_some_and(|list| {
                                list.view
                                    .iter()
                                    .any(|row| list.payload[row.item as usize].label == "map")
                            })
                    })
                    && self.completion_ui.bounds.get().width > 0.
            }
            NavWorkbenchScene::ScratchesTree => {
                self.scratch_create.is_none()
                    && self.documents_ready()
                    && self.scratches_tree_documents() == SCRATCHES_TREE_FILES
            }
            NavWorkbenchScene::CodeVision | NavWorkbenchScene::CodeVisionSoftWrap => {
                self.documents_ready()
                    && self.active_syntax_ready()
                    && self.language_server_settled()
                    && self.vision_scene_document().is_some_and(|doc| {
                        (kind != NavWorkbenchScene::CodeVisionSoftWrap
                            || doc.viewport.borrow().wrap.as_ref().is_some_and(|wrap| {
                                wrap.display_rows()
                                    > doc
                                        .folds
                                        .map()
                                        .display_rows(doc.buffer.as_ref().unwrap().line_count())
                            }))
                            && self.code_vision_label(doc.id, 0).is_some_and(|label| {
                                label.contains("usage") && label.contains("implementation")
                            })
                    })
                    && self.code_vision_settled()
            }
            NavWorkbenchScene::CodeVisionUsages => {
                self.code_vision_settled()
                    && self
                        .popup
                        .as_ref()
                        .and_then(|popup| popup.usages.as_ref())
                        .is_some_and(|usages| {
                            usages.model.query.symbol == "Greeter"
                                && usages.rows.len() > 1
                                && usages.bounds.get().width > 0.
                        })
            }
            NavWorkbenchScene::CodeVisionImplementations => {
                self.code_vision_settled()
                    && self
                        .popup
                        .as_ref()
                        .and_then(|popup| popup.symbols.as_ref())
                        .is_some_and(|targets| targets.rows.len() > 1)
                    && !self.definition_pending()
            }
            NavWorkbenchScene::CodeVisionSettings => self
                .settings_dialog
                .as_ref()
                .is_some_and(|dialog| dialog.page == Page::CodeVision),
            NavWorkbenchScene::ViewDistractionFree
            | NavWorkbenchScene::ViewPresentation
            | NavWorkbenchScene::ViewZen => {
                self.view_mode.mode() == scene_view_mode(kind)
                    && self.documents_ready()
                    && self.active_syntax_ready()
                    && self
                        .bookmarks_gutter_document()
                        .is_some_and(|doc| self.input.bounds.is_some_and(|(id, _)| id == doc.id))
            }
            NavWorkbenchScene::QuickSwitch
            | NavWorkbenchScene::QuickSwitchTheme
            | NavWorkbenchScene::QuickSwitchViewMode
            | NavWorkbenchScene::QuickSwitchKeymap
            | NavWorkbenchScene::QuickSwitchLook
            | NavWorkbenchScene::QuickSwitchFilterTelex => self.quick_switch_scene_ready(kind),
        }
    }

    fn scratch_editor_scene_document(&self) -> Option<&Document> {
        let root = self.scratches_root.as_deref()?;
        self.documents.active().filter(|doc| {
            doc.path.extension().is_some_and(|ext| ext == "ts")
                && crate::state::scratch::relative(root, &doc.path).is_some()
        })
    }

    fn arrange_scratch_editor_scene(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(doc) = self.scratch_editor_scene_document() {
            let Some(buffer) = &doc.buffer else { return };
            if buffer.is_empty() {
                self.settings.navigation_bar_enabled = true;
                self.focus_editor(window, cx);
                self.replace_text_in_range(None, SCRATCH_SOURCE, window, cx);
            } else if self.language_server_settled()
                && !doc.diagnostics.entries.is_empty()
                && doc.completion.showing.is_none()
                && doc.completion.requesting.is_none()
            {
                self.trigger_completion(cx);
            }
            self.hold_scene_caret(cx);
        } else if self.scratch_create.is_none() && self.documents_ready() {
            self.open_scratch_language_picker(window, cx);
            if matches!(self.owned_popup(), Some(Owned::ScratchLanguage))
                && let Some(index) = crate::state::scratch::languages()
                    .iter()
                    .position(|language| language.extension == "ts")
            {
                self.choose_scratch_language(index, window, cx);
            }
        }
    }

    fn scratches_tree_documents(&self) -> usize {
        self.documents
            .tabs
            .iter()
            .filter(|doc| self.scratch_root_for(&doc.path).is_some())
            .count()
    }

    fn arrange_scratches_tree_scene(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.scratches_tree_documents() < SCRATCHES_TREE_FILES {
            if self.scratch_create.is_none() && self.documents_ready() {
                self.open_scratch_language_picker(window, cx);
                if matches!(self.owned_popup(), Some(Owned::ScratchLanguage))
                    && let Some(index) = crate::state::scratch::languages()
                        .iter()
                        .position(|language| language.extension == "txt")
                {
                    self.choose_scratch_language(index, window, cx);
                }
            }
            return;
        }
        if !self.dock.showing(ToolWindowId::Project) {
            self.show_tool_window(ToolWindowId::Project, window, cx);
        }
        if let Some(tree) = &self.project {
            tree.update(cx, |tree, cx| tree.show_scratches_for_scene(cx));
        }
    }

    pub fn scratches_tree_painted(&self, cx: &App) -> bool {
        self.project
            .as_ref()
            .is_some_and(|tree| tree.read(cx).scratches_painted(SCRATCHES_TREE_FILES))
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

    fn bookmarks_window_scene_ready(&self, rows: usize) -> bool {
        self.dock.showing(ToolWindowId::Bookmarks)
            && self.bookmarks_window.files_current
            && self.bookmarks_window.model.tree.len() == rows
    }

    fn arrange_bookmarks_window_scene(
        &mut self,
        kind: NavWorkbenchScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(doc) = self.bookmarks_gutter_document() else {
            if let Some(root) = &self.project_root {
                self.open_document(root.join(BOOKMARKS_FILE), cx);
            }
            return;
        };
        let Some(buffer) = &doc.buffer else { return };
        if !self.active_syntax_ready() {
            return;
        }
        if !self.dock.showing(ToolWindowId::Bookmarks) {
            let document = doc.id;
            let text = buffer.to_string();
            let Some(store) = self.bookmarks.as_mut() else {
                return;
            };
            for ((row, description), key) in BOOKMARK_ROWS.into_iter().zip(BOOKMARK_MNEMONICS) {
                store
                    .add(NewBookmark {
                        path: Path::new(BOOKMARKS_FILE),
                        target: Target::Line(row),
                        text: Some(&text),
                        mnemonic: Mnemonic::new(key),
                        description,
                        replace: false,
                    })
                    .expect("add the Bookmarks window scene line");
            }
            store
                .add(NewBookmark {
                    path: Path::new("README.md"),
                    target: Target::File,
                    text: None,
                    mnemonic: None,
                    description: "Fixture notes",
                    replace: false,
                })
                .expect("add the Bookmarks window scene file");
            self.reconcile_document_bookmarks(document);
            self.show_tool_window(ToolWindowId::Bookmarks, window, cx);
            self.sync_bookmarks_window(cx);
            self.bookmarks_window.model.tree.move_selection(1);
        }
        if kind == NavWorkbenchScene::BookmarksDescriptionTelex && self.owned_popup().is_none() {
            let mark = self
                .bookmarks
                .as_ref()
                .unwrap()
                .by_mnemonic(Mnemonic::new('3').unwrap())
                .unwrap();
            let (id, len) = (mark.id, mark.description.encode_utf16().count());
            self.open_bookmark_description(id, window, cx);
            self.replace_and_mark_text_in_range(Some(0..len), "tiếng", None, window, cx);
            self.hold_scene_caret(cx);
        }
    }
}

fn scene_view_mode(kind: NavWorkbenchScene) -> ViewMode {
    match kind {
        NavWorkbenchScene::ViewDistractionFree => ViewMode::DistractionFree,
        NavWorkbenchScene::ViewPresentation => ViewMode::Presentation,
        NavWorkbenchScene::ViewZen => ViewMode::Zen,
        _ => unreachable!("view mode scene"),
    }
}

impl Foundation {
    fn arrange_todo_settings_scene(
        &mut self,
        kind: NavWorkbenchScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings_dialog.is_none() {
            self.open_settings_dialog(Page::Todo, window, cx);
        }
        if !self
            .settings_dialog
            .as_ref()
            .is_some_and(|dialog| dialog.page == Page::Todo)
        {
            return;
        }
        if self.settings.todo_patterns.is_empty() {
            self.replace_text_in_range(None, TODO_SCENE_PATTERN, window, cx);
            self.add_todo_pattern(window, cx);
        }
        match kind {
            NavWorkbenchScene::TodoSettingsTelex if self.input_composition().is_none() => {
                self.replace_and_mark_text_in_range(None, "tiếng", None, window, cx);
            }
            NavWorkbenchScene::TodoSettingsInvalid
                if self.settings_dialog.as_ref().unwrap().todo_error.is_none() =>
            {
                self.replace_text_in_range(None, "[", window, cx);
                self.add_todo_pattern(window, cx);
            }
            _ => {}
        }
        self.hold_scene_caret(cx);
    }

    fn todo_settings_scene_ready(&self, kind: NavWorkbenchScene) -> bool {
        self.settings_dialog.as_ref().is_some_and(|dialog| {
            dialog.page == Page::Todo
                && self.settings.todo_patterns.len() == 1
                && self.settings.todo_patterns[0].pattern == TODO_SCENE_PATTERN
                && match kind {
                    NavWorkbenchScene::TodoSettings => dialog.todo_error.is_none(),
                    NavWorkbenchScene::TodoSettingsTelex => dialog
                        .todo_input
                        .composition()
                        .is_some_and(|mark| mark.text == "tiếng"),
                    NavWorkbenchScene::TodoSettingsInvalid => dialog
                        .todo_error
                        .as_ref()
                        .is_some_and(|error| error.contains("unclosed character class")),
                    _ => false,
                }
        })
    }
}

impl Foundation {
    fn arrange_todo_scene(
        &mut self,
        kind: NavWorkbenchScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use tempest_scopes::{BuiltIn, ScopeRef};

        let file = if kind == NavWorkbenchScene::TodoEmpty {
            BOOKMARKS_FILE
        } else {
            TODO_FILE
        };
        let Some(path) = self
            .canonical_file_operation_root
            .as_ref()
            .map(|root| root.join(file))
        else {
            return;
        };
        if !self
            .documents
            .active()
            .is_some_and(|doc| doc.matches_file_path(&path))
        {
            self.open_document(path, cx);
            return;
        }
        if !self.documents_ready() {
            return;
        }
        if !self.dock.showing(ToolWindowId::Todo) {
            self.show_tool_window(ToolWindowId::Todo, window, cx);
        }
        let scope = match kind {
            NavWorkbenchScene::TodoCurrentFile | NavWorkbenchScene::TodoEmpty => {
                BuiltIn::CurrentFile
            }
            _ => BuiltIn::ProjectFiles,
        };
        self.set_todo_scope(ScopeRef::BuiltIn(scope), cx);
        if kind == NavWorkbenchScene::TodoPowerSave && self.todo_window.settled() {
            self.set_power_save(true, cx);
        }
        self.hold_scene_caret(cx);
    }

    fn todo_scene_ready(&self, kind: NavWorkbenchScene) -> bool {
        use tempest_scopes::{BuiltIn, ScopeRef};

        self.dock.showing(ToolWindowId::Todo)
            && self.documents_ready()
            && self.active_syntax_ready()
            && self.todo_window.settled()
            && match kind {
                NavWorkbenchScene::TodoWindow => {
                    self.todo_window.scope == ScopeRef::BuiltIn(BuiltIn::ProjectFiles)
                        && self.todo_window.model.tree.len() >= 5
                }
                NavWorkbenchScene::TodoCurrentFile => {
                    self.todo_window.scope == ScopeRef::BuiltIn(BuiltIn::CurrentFile)
                        && self.todo_window.model.tree.len() == 3
                }
                NavWorkbenchScene::TodoEmpty => {
                    self.todo_window.scope == ScopeRef::BuiltIn(BuiltIn::CurrentFile)
                        && self.todo_window.model.tree.is_empty()
                }
                NavWorkbenchScene::TodoPowerSave => {
                    self.power_save() && self.todo_window.model.tree.len() >= 5
                }
                _ => false,
            }
    }
}

impl Foundation {
    fn arrange_navigation_bar_scene(
        &mut self,
        kind: NavWorkbenchScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::state::navigation_bar::Target;

        let Some(path) = self
            .project_root
            .as_ref()
            .map(|root| root.join(BOOKMARKS_FILE))
        else {
            return;
        };
        if !self.settings.navigation_bar_enabled {
            self.settings.navigation_bar_enabled = true;
            cx.notify();
        }
        let Some(doc) = self
            .documents
            .active()
            .filter(|doc| doc.matches_file_path(&path))
        else {
            self.open_document(path, cx);
            return;
        };
        let Some(buffer) = &doc.buffer else { return };
        let caret = buffer.line_to_byte(6);
        if doc.selections.selections[0].head != caret {
            self.focus_editor(window, cx);
            self.select_at(caret, false, false, cx);
            self.hold_scene_caret(cx);
            return;
        }
        if kind == NavWorkbenchScene::NavigationBar
            || !self.navigation_bar_scene_ready(NavWorkbenchScene::NavigationBar)
        {
            return;
        }
        if !matches!(self.owned_popup(), Some(Owned::NavigationBar))
            && let Some(file) = self
                .navigation_crumbs()
                .iter()
                .position(|crumb| matches!(crumb.target, Target::File(_)))
        {
            self.open_navigation_crumb(file, window, cx);
        }
        if kind == NavWorkbenchScene::NavigationBarFilterTelex
            && self.navigation_dropdown_ready()
            && self.input_composition().is_none()
        {
            self.replace_and_mark_text_in_range(None, "tiếng", None, window, cx);
            self.sync_navigation_filter();
        }
        self.hold_scene_caret(cx);
    }

    fn navigation_bar_scene_ready(&self, kind: NavWorkbenchScene) -> bool {
        use crate::state::navigation_bar::Target;
        self.settings.navigation_bar_enabled
            && self.documents_ready()
            && self.active_syntax_ready()
            && self.language_server_settled()
            && self.bookmarks_gutter_document().is_some_and(|doc| {
                self.active_outline()
                    .1
                    .is_some_and(|outline| outline.version == doc.version)
            })
            && self.navigation_crumbs().last().is_some_and(|crumb| {
                matches!(crumb.target, Target::Symbol { .. }) && crumb.label == "greeting"
            })
            && (kind == NavWorkbenchScene::NavigationBar || self.navigation_dropdown_ready())
            && (kind != NavWorkbenchScene::NavigationBarFilterTelex
                || self
                    .input_composition()
                    .is_some_and(|mark| mark.text == "tiếng"))
    }
}

impl Foundation {
    fn vision_scene_document(&self) -> Option<&Document> {
        let path = self.project_root.as_ref()?.join(VISION_FILE);
        self.documents
            .active()
            .filter(|doc| doc.matches_file_path(&path))
    }

    fn arrange_code_vision_scene(
        &mut self,
        kind: NavWorkbenchScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(doc) = self.vision_scene_document() else {
            if let Some(root) = &self.project_root {
                self.open_document(root.join(VISION_FILE), cx);
            }
            return;
        };
        if doc.buffer.is_none() {
            return;
        }
        if kind == NavWorkbenchScene::CodeVisionSoftWrap
            && !crate::soft_wrap::enabled(&self.settings, doc, doc.views.live)
        {
            self.toggle_soft_wrap(cx);
        }
        self.focus_editor(window, cx);
        self.hold_scene_caret(cx);
    }
}

impl Foundation {
    pub(crate) fn observe_code_vision_scene(&mut self, hits: &[crate::code_vision::Hit]) {
        self.code_vision.scene_hit = hits
            .iter()
            .find(|hit| {
                hit.declaration_start() == 0 && Some(hit.kind()) == self.code_vision.scene_query
            })
            .cloned();
    }

    fn arrange_code_vision_click_scene(
        &mut self,
        kind: NavWorkbenchScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::state::code_vision::QueryKind;

        if self.popup.is_some() {
            self.hold_scene_caret(cx);
            return;
        }
        if self.definition_pending() {
            return;
        }
        if self.nav_workbench_scene_ready(NavWorkbenchScene::CodeVision)
            && let Some(hit) = self.code_vision.scene_hit.take()
        {
            self.code_vision.scene_query = None;
            self.open_code_vision(&hit, window, cx);
            self.hold_scene_caret(cx);
            return;
        }
        self.code_vision.scene_query = Some(match kind {
            NavWorkbenchScene::CodeVisionUsages => QueryKind::Usages,
            _ => QueryKind::Implementations,
        });
        self.arrange_code_vision_scene(NavWorkbenchScene::CodeVision, window, cx);
    }
}

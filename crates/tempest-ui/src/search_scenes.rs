use crate::{
    find_usages::ClassifiedUsages,
    find_window::result_file,
    foundation::Foundation,
    state::{
        find_results::{GroupKind, Row, RowKey, Status, TextQuery},
        find_usages::{Scope, UsageQuery},
        lsp::UsageTarget,
        scenes::SearchScene,
    },
};
use gpui::{Context, EntityInputHandler, Window};
use std::{path::Path, sync::atomic::AtomicBool};
use tempest_text::SearchOptions;

impl Foundation {
    pub fn arrange_search_scene(
        &mut self,
        kind: SearchScene,
        fixture: &Path,
        trust_directory: &Path,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Repository discovery and TypeScript lookup also use this PATH.
        // This fixture has no repository and can render without a server.
        self.lsp_environment.path.clear();
        self.open_project(fixture.to_owned(), cx);
        self.begin_folder_trust(trust_directory.to_owned(), cx);
        if kind != SearchScene::Searching {
            self.open_document(fixture.join("src/router.ts"), cx);
        }
        if kind == SearchScene::ReplaceOutcome {
            self.open_document(fixture.join("src/cache.ts"), cx);
        }
        // Start after the trust prompt has closed and the document is ready.
        self.find_window_scene_started = false;
    }

    pub fn advance_search_scene(
        &mut self,
        kind: SearchScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.trust_dialog_visible() || !self.documents_ready() {
            return;
        }
        if kind.is_everywhere() {
            if !self.find_window_scene_started {
                self.find_window_scene_started = true;
                self.open_search_everywhere(window, cx);
                self.populate_everywhere_scene(kind, window, cx);
            }
            return;
        }
        if matches!(
            kind,
            SearchScene::UsagesPopup | SearchScene::UsagesPopupAnalysing
        ) {
            self.advance_usages_popup_scene(kind, window, cx);
            return;
        }
        if matches!(kind, SearchScene::UsagesResults | SearchScene::UsagesEmpty) {
            self.advance_find_usages_scene(kind, window, cx);
            return;
        }
        if !self.find_window_scene_started {
            self.find_window_scene_started = true;
            let pattern = match kind {
                SearchScene::Results | SearchScene::Searching => "session",
                SearchScene::Empty => "absent",
                SearchScene::Telex => "",
                SearchScene::PinnedTabs => "session",
                SearchScene::Preview => "sessionKey",
                SearchScene::ReplacePreview | SearchScene::ReplaceOutcome => "session(Cache|Key)",
                SearchScene::UsagesResults
                | SearchScene::UsagesEmpty
                | SearchScene::UsagesPopup
                | SearchScene::UsagesPopupAnalysing
                | SearchScene::EverywhereAll
                | SearchScene::EverywhereClasses
                | SearchScene::EverywhereText
                | SearchScene::EverywhereTelex => unreachable!(),
            };
            let replacing = matches!(
                kind,
                SearchScene::ReplacePreview | SearchScene::ReplaceOutcome
            );
            self.begin_text_find(
                TextQuery {
                    pattern: pattern.into(),
                    masks: if kind == SearchScene::Preview {
                        "src/preview.ts".into()
                    } else {
                        String::new()
                    },
                    options: SearchOptions {
                        regex: replacing,
                        ..SearchOptions::default()
                    },
                    replace: replacing.then(|| "project$1".into()),
                    ..TextQuery::default()
                },
                window,
                cx,
            );
            if kind == SearchScene::Searching {
                self.hold_search_scene(cx);
            } else if kind == SearchScene::Telex {
                self.replace_and_mark_text_in_range(None, "tiếng", None, window, cx);
            } else {
                self.start_text_find(cx);
            }
        }
        if kind == SearchScene::PinnedTabs
            && let Some(session) = self.find_window.window.active()
            && matches!(session.run.status, Status::Done(_))
        {
            let sessions = &self.find_window.window.sessions;
            if let Some(pattern) = ["cache", "export"].get(sessions.len() - 1) {
                self.toggle_find_pin(session.id, window, cx);
                self.begin_text_find(
                    TextQuery {
                        pattern: (*pattern).into(),
                        ..TextQuery::default()
                    },
                    window,
                    cx,
                );
                self.start_text_find(cx);
            } else if !session.pinned {
                self.select_find_tab(sessions[1].id, window, cx);
            }
        }
        if kind == SearchScene::Results
            && let Some(session) = self.find_window.window.active_mut()
            && matches!(session.run.status, Status::Done(_))
            && session.selected.is_none()
        {
            if let Some(Row::File(group, file)) = session.tree.row(0) {
                let key = crate::state::find_results::RowKey::File(group, file.path.clone());
                session.tree.toggle(&key);
            }
            self.focus_find_window(crate::find_window::Focus::Tree, window, cx);
            self.select_find_row(2, cx);
            let session = self.find_window.window.active_mut().unwrap();
            if let Some(key) = session.selected.clone() {
                session.toggle_excluded(&key);
            }
        }
        if kind == SearchScene::Preview
            && let Some(session) = self.find_window.window.active()
            && matches!(session.run.status, Status::Done(_))
            && session.selected.is_none()
        {
            let a = cx.global::<crate::theme_adapter::ThemeAdapter>();
            let s = &a.scales;
            let m = &s.metric;
            let rows = 2. * m.find_window_preview_context_rows + 1.;
            self.resize_dock(
                rows * s.typography.code_md.line
                    + m.dock_resize_handle
                    + m.dock_tabstrip_height
                    + m.find_window_session_height
                    + m.find_row_height
                    + s.border.hairline,
                a,
                window,
            );
            self.focus_find_window(crate::find_window::Focus::Tree, window, cx);
            self.select_find_row(1, cx);
        }
        if kind == SearchScene::ReplacePreview
            && let Some(session) = self.find_window.window.active_mut()
            && matches!(session.run.status, Status::Done(_))
            && session.selected.is_none()
        {
            let excluded = session.tree.row(2).unwrap().key();
            session.toggle_excluded(&excluded);
            self.focus_find_window(crate::find_window::Focus::Tree, window, cx);
            self.select_find_row(1, cx);
        }
        if kind == SearchScene::ReplaceOutcome
            && let Some(session) = self.find_window.window.active()
            && matches!(session.run.status, Status::Done(_))
            && session.replace_outcome.is_none()
            && self.find_window.replace.running.is_none()
            && self.find_window.replace.confirmation.is_none()
        {
            let doc = self
                .documents
                .tabs
                .iter_mut()
                .find(|doc| doc.path.ends_with("src/cache.ts"))
                .unwrap();
            let end = doc.buffer.as_ref().unwrap().len_bytes();
            let change = tempest_text::Transaction::new(
                vec![tempest_text::Change::new(
                    end..end,
                    "// Edited since preview\n",
                )],
                doc.selections.clone(),
                doc.selections.clone(),
            );
            doc.apply(
                &change,
                tempest_text::EditKind::Isolated,
                std::time::Duration::ZERO,
            )
            .unwrap();
            self.request_find_replace(true, window, cx);
            self.confirm_find_replace(window, cx);
        }
    }

    pub fn search_scene_ready(&self, kind: SearchScene) -> bool {
        if kind.is_everywhere() {
            use crate::state::search_everywhere::{Row, Tab};
            return self.everywhere().is_some_and(|session| match kind {
                SearchScene::EverywhereAll => {
                    let model = &session.model;
                    model.tab == Tab::All
                        && Tab::ORDER[1..]
                            .iter()
                            .all(|&tab| model.rows.contains(&Row::Heading(tab)))
                        && model.rows.contains(&Row::More(Tab::Classes))
                        && model.file_rows().is_some()
                        && model.text.ready().is_some()
                }
                SearchScene::EverywhereClasses => {
                    session.model.tab == Tab::Classes && session.model.rows.len() == 6
                }
                SearchScene::EverywhereText => {
                    session.model.tab == Tab::Text
                        && session
                            .model
                            .text
                            .ready()
                            .is_some_and(|text| !text.rows.is_empty())
                }
                SearchScene::EverywhereTelex => {
                    session.model.query == "tiếng"
                        && self.line_input.as_ref().is_some_and(|input| {
                            input.composition().is_some_and(|mark| mark.text == "tiếng")
                        })
                }
                _ => unreachable!(),
            });
        }
        if matches!(
            kind,
            SearchScene::UsagesPopup | SearchScene::UsagesPopupAnalysing
        ) {
            return self
                .popup
                .as_ref()
                .and_then(|popup| popup.usages.as_ref())
                .is_some_and(|popup| {
                    popup.bounds.get().height > 0.
                        && if kind == SearchScene::UsagesPopup {
                            popup.rows.len() == 8
                        } else {
                            matches!(
                                popup.model.status,
                                crate::state::find_usages::PopupStatus::Analysing
                            )
                        }
                });
        }
        let Some(session) = self.find_window.window.active() else {
            return false;
        };
        match kind {
            SearchScene::Results => {
                matches!(session.run.status, Status::Done(_)) && session.selected.is_some()
            }
            SearchScene::Empty => {
                matches!(&session.run.status, Status::Done(summary) if summary.matches == 0)
            }
            SearchScene::Searching => {
                matches!(session.run.status, Status::Searching) && !session.tree.is_empty()
            }
            SearchScene::Telex => session.header.query.composition().is_some(),
            SearchScene::PinnedTabs => {
                self.find_window.window.sessions.len() == 3 && session.pinned
            }
            SearchScene::Preview | SearchScene::ReplacePreview => self
                .find_window
                .preview
                .source
                .as_ref()
                .is_some_and(Result::is_ok),
            SearchScene::ReplaceOutcome => {
                session.replace_outcome.as_ref().is_some_and(|outcome| {
                    outcome.files == 2 && outcome.stale == 1 && outcome.save_all
                })
            }
            SearchScene::UsagesResults => self
                .find_window
                .preview
                .source
                .as_ref()
                .is_some_and(Result::is_ok),
            SearchScene::UsagesPopup
            | SearchScene::UsagesPopupAnalysing
            | SearchScene::EverywhereAll
            | SearchScene::EverywhereClasses
            | SearchScene::EverywhereText
            | SearchScene::EverywhereTelex => unreachable!(),
            SearchScene::UsagesEmpty => {
                matches!(&session.run.status, Status::Done(summary) if summary.matches == 0)
            }
        }
    }

    fn populate_everywhere_scene(
        &mut self,
        kind: SearchScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::state::{
            lsp::{DefinitionTarget, SymbolTarget},
            search_everywhere::{Answer, SourceState, Tab},
            symbols::workspace_rows,
        };
        use tempest_lsp::{lifecycle::Encoding, sync::Position};
        match kind {
            SearchScene::EverywhereTelex => {
                self.replace_and_mark_text_in_range(None, "tiếng", None, window, cx);
                return;
            }
            SearchScene::EverywhereText => self.switch_everywhere_tab(Tab::Text, cx),
            SearchScene::EverywhereClasses => self.switch_everywhere_tab(Tab::Classes, cx),
            _ => {}
        }
        self.replace_text_in_range(None, "search", window, cx);
        self.sync_search_everywhere(cx);
        if !matches!(
            kind,
            SearchScene::EverywhereAll | SearchScene::EverywhereClasses
        ) {
            return;
        }
        let root = self
            .canonical_file_operation_root
            .as_ref()
            .or(self.project_root.as_ref())
            .unwrap();
        let key = tempest_project::DocumentKey::new(root.join("src/search.ts")).unwrap();
        let targets = [
            ("SearchIndex", 5),
            ("SearchQuery", 11),
            ("SearchScope", 10),
            ("SearchResults", 5),
            ("SearchSession", 5),
            ("SearchHistory", 5),
            ("searchFiles", 12),
        ]
        .into_iter()
        .enumerate()
        .map(|(line, (name, kind))| SymbolTarget {
            name: name.into(),
            kind,
            container: None,
            target: DefinitionTarget {
                key: key.clone(),
                position: Position { line, character: 0 },
                encoding: Encoding::Utf16,
            },
        })
        .collect();
        let rows = workspace_rows(targets, root);
        let generation = self.everywhere().unwrap().model.generation;
        self.apply_everywhere_answer(
            self.popup_generation,
            generation,
            Answer::Symbols(SourceState::Ready(rows)),
            cx,
        );
    }

    fn advance_find_usages_scene(
        &mut self,
        kind: SearchScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use tempest_lsp::{
            lifecycle::Encoding,
            sync::{Position, Range},
        };
        use tempest_project::DocumentKey;
        if !self.find_window_scene_started {
            let Some(root) = self.canonical_file_operation_root.clone() else {
                return;
            };
            self.find_window_scene_started = true;
            let results = kind == SearchScene::UsagesResults;
            let symbol = if results {
                "sessionCount"
            } else {
                "unusedHelper"
            };
            let origin = DocumentKey::new(root.join("src/session.ts")).unwrap();
            let targets = if results {
                [
                    ("src/router.ts", 0, 9),
                    ("src/reader.ts", 0, 33),
                    ("src/writer.ts", 2, 4),
                ]
                .into_iter()
                .map(|(path, line, character)| UsageTarget {
                    key: DocumentKey::new(root.join(path)).unwrap(),
                    encoding: Encoding::Utf16,
                    range: Range {
                        start: Position { line, character },
                        end: Position {
                            line,
                            character: character + symbol.len(),
                        },
                    },
                })
                .collect()
            } else {
                Vec::new()
            };
            self.arrange_usages_answer(
                UsageQuery {
                    symbol: symbol.into(),
                    origin,
                    byte: if results { 11 } else { 38 },
                    scope: Scope::AllPlaces,
                },
                &root,
                targets,
                window,
                cx,
            );
        }
        if kind == SearchScene::UsagesResults
            && let Some(session) = self.find_window.window.active_mut()
            && matches!(session.run.status, Status::Done(_))
            && session.selected.is_none()
        {
            session
                .tree
                .set_expanded(&RowKey::Group(GroupKind::Read), false);
            let write = RowKey::Group(GroupKind::Write);
            if let Some(index) = session.tree.index_of(&write) {
                self.select_find_row(index + 2, cx);
            }
        }
    }

    fn advance_usages_popup_scene(
        &mut self,
        kind: SearchScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use tempest_lsp::{
            lifecycle::Encoding,
            sync::{Position, Range},
        };
        use tempest_project::DocumentKey;
        if self.find_window_scene_started {
            return;
        }
        let Some(root) = self.canonical_file_operation_root.clone() else {
            return;
        };
        self.find_window_scene_started = true;
        let symbol = "sessionCount";
        let origin = DocumentKey::new(root.join("src/router.ts")).unwrap();
        self.select_at(9, false, false, cx);
        self.begin_usages_popup(
            UsageQuery {
                origin,
                byte: 9,
                symbol: symbol.into(),
                scope: Scope::Project,
            },
            None,
            window,
            cx,
        );
        if kind == SearchScene::UsagesPopupAnalysing {
            return;
        }
        let targets = [
            ("router.ts", 0, 9),
            ("router.ts", 1, 5),
            ("router.ts", 2, 5),
            ("reader.ts", 0, 27),
            ("reader.ts", 1, 5),
            ("reader.ts", 2, 5),
            ("writer.ts", 0, 0),
            ("writer.ts", 1, 0),
        ]
        .into_iter()
        .map(|(name, line, character)| UsageTarget {
            key: DocumentKey::new(root.join("src").join(name)).unwrap(),
            encoding: Encoding::Utf16,
            range: Range {
                start: Position { line, character },
                end: Position {
                    line,
                    character: character + symbol.len(),
                },
            },
        })
        .collect();
        let files = crate::state::find_usages::classify(
            targets,
            symbol,
            &Default::default(),
            &root,
            &AtomicBool::new(false),
        );
        self.finish_usages_popup(
            Ok(ClassifiedUsages {
                files,
                capped: false,
                timing: None,
            }),
            cx,
        );
        self.popup.as_mut().unwrap().state.select(1);
    }

    fn hold_search_scene(&mut self, cx: &mut Context<Self>) {
        let root = self.canonical_file_operation_root.clone().unwrap();
        // Search the fixture, then hold the first file as a deterministic partial result.
        cx.spawn(async move |this, cx| {
            let file = cx
                .background_executor()
                .spawn(async move {
                    let file = std::sync::Mutex::new(None);
                    tempest_project::search_project(
                        &tempest_project::SearchRequest {
                            root,
                            pattern: "session".into(),
                            options: Default::default(),
                            include: vec!["src/cache.ts".into()],
                            exclude: vec![],
                            include_node_modules: false,
                            replace_with: None,
                        },
                        &AtomicBool::new(false),
                        &|event| *file.lock().unwrap() = Some(event),
                    )
                    .unwrap();
                    result_file(file.into_inner().unwrap().unwrap(), None)
                })
                .await;
            let _ = this.update(cx, |this, cx| this.hold_find_scene(file, cx));
        })
        .detach();
    }
}

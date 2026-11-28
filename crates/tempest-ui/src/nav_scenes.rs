use std::path::Path;

use gpui::{Context, EntityInputHandler, Window};
use tempest_text::Buffer;

use crate::{
    breadcrumbs::Placement,
    foundation::Foundation,
    recent_locations::Snippet,
    state::{
        call_hierarchy::{Mode, Session},
        dock::ToolWindowId,
        navigation::Location,
        outline::Status,
        scenes::NavScene,
        structure::Options,
        virtual_tree::Key,
    },
};

pub const OUTLINE_FILE: &str = "src/navigation/outline.ts";
pub const CALLERS_FILE: &str = "src/navigation/callers.ts";
const RECENT_TELEX_FILE: &str = "src/session/store.ts";
const RECENT_QUERY: &str = "outline";
const RECENT_MARK: &str = "xoá";
const METHOD: &str = "currentBalance";
const FILTER_QUERY: &str = "ret";
const FILTER_MARK: &str = "tiế";
const SORTED_OPTIONS: Options = Options {
    sort_alphabetically: true,
    show_fields: false,
};

pub fn fixture(kind: NavScene) -> &'static str {
    match kind {
        NavScene::Structure
        | NavScene::StructureNoServer
        | NavScene::StructureFilter
        | NavScene::StructureFilterTelex
        | NavScene::StructureSorted => OUTLINE_FILE,
        NavScene::StructureEmpty => "README.md",
        NavScene::BreadcrumbsBottom | NavScene::BreadcrumbsTop | NavScene::BreadcrumbsSiblings => {
            OUTLINE_FILE
        }
        NavScene::CallHierarchyCallers | NavScene::CallHierarchyRecursive => OUTLINE_FILE,
        NavScene::CallHierarchyCallees
        | NavScene::CallHierarchyEmpty
        | NavScene::CallHierarchyError => CALLERS_FILE,
        NavScene::RecentLocations
        | NavScene::RecentLocationsFiltered
        | NavScene::RecentLocationsTelex
        | NavScene::RecentLocationsEmpty
        | NavScene::RecentLocationsChanged => OUTLINE_FILE,
    }
}

fn breadcrumb_placement(kind: NavScene) -> Option<Placement> {
    match kind {
        NavScene::BreadcrumbsBottom => Some(Placement::Bottom),
        NavScene::BreadcrumbsTop | NavScene::BreadcrumbsSiblings => Some(Placement::Top),
        _ => None,
    }
}

impl Foundation {
    pub fn arrange_nav_scene(
        &mut self,
        kind: NavScene,
        root: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = root.join(fixture(kind));
        let Some(doc) = self.documents.active().filter(|doc| doc.path == path) else {
            self.open_document(path, cx);
            return;
        };
        if doc.buffer.is_none() {
            return;
        }
        if is_call_hierarchy_scene(kind) {
            self.arrange_call_hierarchy_scene(kind, window, cx);
            return;
        }
        if let Some((query, marked, _)) = recent_location_presentation(kind) {
            self.arrange_recent_locations_scene(root, kind, query, marked, window, cx);
            return;
        }
        if let Some(placement) = breadcrumb_placement(kind) {
            self.arrange_breadcrumb_scene(placement, cx);
            if kind == NavScene::BreadcrumbsSiblings
                && self.language_server_settled()
                && self.breadcrumb_path_ready(METHOD)
                && self.sibling_anchor().is_none()
            {
                self.open_innermost_crumb_siblings(window, cx);
            }
            return;
        }
        if !self.dock.showing(ToolWindowId::Structure) {
            self.toggle_tool_window(ToolWindowId::Structure, window, cx);
            self.focus_editor(window, cx);
        }
        if kind == NavScene::Structure
            && let Some(outline) = self.active_outline().1
            && let Some(method) = outline.data.nodes.iter().find(|node| node.name == METHOD)
            && self.documents.active().unwrap().selections.selections[0].head
                != method.selection.start
        {
            self.select_at(method.selection.start, false, false, cx);
        }
        match kind {
            NavScene::StructureFilter => {
                self.arrange_structure_filter(FILTER_QUERY, false, window, cx);
            }
            NavScene::StructureFilterTelex => {
                self.arrange_structure_filter(FILTER_MARK, true, window, cx);
            }
            NavScene::StructureSorted if self.structure.model.options != SORTED_OPTIONS => {
                self.structure.model.options = SORTED_OPTIONS;
                cx.notify();
            }
            _ => {}
        }
        self.hold_scene_caret(cx);
    }

    pub fn nav_scene_ready(&self, kind: NavScene) -> bool {
        let Some(doc) = self.documents.active() else {
            return false;
        };
        if !doc.path.ends_with(fixture(kind)) {
            return false;
        }
        if is_call_hierarchy_scene(kind) {
            return self.call_hierarchy_scene_ready(kind);
        }
        if let Some((query, marked, count)) = recent_location_presentation(kind) {
            return self.recent_locations_scene_ready(
                query,
                marked,
                count,
                kind == NavScene::RecentLocationsChanged,
            );
        }
        if breadcrumb_placement(kind).is_none() && !self.dock.showing(ToolWindowId::Structure) {
            return false;
        }
        let (status, outline) = self.active_outline();
        let structure_ready = || {
            self.language_server_settled()
                && status == Status::Ready
                && outline.is_some_and(|outline| outline.version == doc.version)
                && self.structure_presentation_ready()
        };
        let tree = self.structure.model.visible();
        match kind {
            NavScene::Structure => {
                structure_ready()
                    && tree
                        .selected()
                        .and_then(|key| tree.get(key))
                        .is_some_and(|row| row.name == METHOD)
            }
            NavScene::StructureEmpty => {
                self.language_server_settled() && status == Status::NoLanguage
            }
            NavScene::StructureNoServer => {
                self.language_server_not_found() && status == Status::NotRunning
            }
            NavScene::StructureFilter => {
                structure_ready()
                    && self.structure_filter_focused()
                    && self.structure.filter.text() == FILTER_QUERY
                    && tree.rows().iter().any(|row| {
                        tree.get(&row.key)
                            .is_some_and(|symbol| !symbol.positions.is_empty())
                    })
            }
            NavScene::StructureFilterTelex => {
                structure_ready()
                    && self.structure_filter_focused()
                    && self
                        .structure
                        .filter
                        .composition()
                        .is_some_and(|mark| mark.text == FILTER_MARK)
            }
            NavScene::StructureSorted => {
                structure_ready()
                    && self.structure.model.options == SORTED_OPTIONS
                    && !tree.is_empty()
            }
            NavScene::BreadcrumbsBottom
            | NavScene::BreadcrumbsTop
            | NavScene::BreadcrumbsSiblings => {
                self.language_server_settled()
                    && self.breadcrumbs_visible()
                    && breadcrumb_placement(kind) == Some(self.settings.breadcrumbs_placement)
                    && self.breadcrumb_path_ready(METHOD)
                    && (kind != NavScene::BreadcrumbsSiblings || self.sibling_anchor().is_some())
            }
            NavScene::CallHierarchyCallers
            | NavScene::CallHierarchyCallees
            | NavScene::CallHierarchyRecursive
            | NavScene::CallHierarchyEmpty
            | NavScene::CallHierarchyError
            | NavScene::RecentLocations
            | NavScene::RecentLocationsFiltered
            | NavScene::RecentLocationsTelex
            | NavScene::RecentLocationsEmpty
            | NavScene::RecentLocationsChanged => unreachable!(),
        }
    }

    fn arrange_breadcrumb_scene(&mut self, placement: Placement, cx: &mut Context<Self>) {
        if placement == Placement::Top && self.settings.breadcrumbs_placement != placement {
            let directory = self
                .config_directory
                .as_ref()
                .expect("scene config directory");
            std::fs::write(
                directory.join("settings.json"),
                r#"{"editor.breadcrumbs.placement": "top"}"#,
            )
            .expect("scene settings file");
            self.apply_settings(crate::foundation::read_settings(directory), cx);
        }

        let doc = self.documents.active().unwrap();
        if let Some(outline) = self
            .active_outline()
            .1
            .filter(|outline| outline.version == doc.version)
            && let Some(method) = outline.data.nodes.iter().find(|node| node.name == METHOD)
            && doc.selections.selections[0].head != method.selection.start
        {
            self.select_at(method.selection.start, false, false, cx);
        }
        self.hold_scene_caret(cx);
    }

    fn arrange_structure_filter(
        &mut self,
        query: &str,
        marked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.structure_filter_focused() {
            self.focus_structure_filter(window, cx);
        }
        let filter = &self.structure.filter;
        let text = filter.text();
        if text == query && filter.composition().is_some() == marked {
            return;
        }
        let range = Some(0..text.encode_utf16().count());
        if marked {
            self.replace_and_mark_text_in_range(range, query, None, window, cx);
        } else {
            self.replace_text_in_range(range, query, window, cx);
        }
    }
}

fn is_call_hierarchy_scene(kind: NavScene) -> bool {
    matches!(
        kind,
        NavScene::CallHierarchyCallers
            | NavScene::CallHierarchyCallees
            | NavScene::CallHierarchyRecursive
            | NavScene::CallHierarchyEmpty
            | NavScene::CallHierarchyError
    )
}

fn call_hierarchy_scene_mode(kind: NavScene) -> Mode {
    match kind {
        NavScene::CallHierarchyCallees | NavScene::CallHierarchyRecursive => Mode::Callees,
        _ => Mode::Callers,
    }
}

fn call_hierarchy_scene_child(session: &Session, kind: NavScene) -> Option<&Key> {
    let tree = session.tree();
    let root = tree.rows().first()?;
    if !root.expanded || root.loading {
        return None;
    }
    tree.rows()
        .iter()
        .skip(1)
        .take_while(|visible| visible.depth != 0)
        .find(|visible| {
            visible.depth == 1
                && tree.get(&visible.key).is_some_and(|row| {
                    !row.from_ranges.is_empty()
                        && row.recursive == (kind == NavScene::CallHierarchyRecursive)
                })
        })
        .map(|visible| &visible.key)
}

impl Foundation {
    fn arrange_call_hierarchy_scene(
        &mut self,
        kind: NavScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = ToolWindowId::CallHierarchy;
        if !self.dock.showing(id) {
            self.show_tool_window(id, window, cx);
        }
        self.hold_scene_caret(cx);
        if kind == NavScene::CallHierarchyEmpty || !self.language_server_settled() {
            return;
        }
        if self.call_hierarchy.awaiting_invocation() {
            let doc = self.documents.active().unwrap();
            if self.lsp_attached.get(&doc.id) != doc.key() {
                return;
            }
            let buffer = doc.buffer.as_ref().unwrap();
            let byte = match kind {
                NavScene::CallHierarchyError => Some(buffer.len_bytes()),
                NavScene::CallHierarchyCallees => buffer.to_string().find("weeklyLedgerTotal"),
                _ => buffer.to_string().find("ledgerTotal("),
            };
            if let Some(byte) = byte {
                self.select_at(byte, false, false, cx);
                self.show_call_hierarchy(window, cx);
            }
            return;
        }
        let Some(session) = self.call_hierarchy.session.as_ref() else {
            return;
        };
        let mode = call_hierarchy_scene_mode(kind);
        if session.mode != mode {
            self.set_call_hierarchy_mode(mode, cx);
            cx.notify();
            return;
        }
        if let Some(key) = call_hierarchy_scene_child(session, kind)
            && session.tree().selected() != Some(key)
        {
            let key = key.clone();
            self.select_call_hierarchy_row((session.generation, mode), &key, window, cx);
        }
    }

    fn call_hierarchy_scene_ready(&self, kind: NavScene) -> bool {
        if !self.language_server_settled() || !self.dock.showing(ToolWindowId::CallHierarchy) {
            return false;
        }
        let hierarchy = &self.call_hierarchy;
        match kind {
            NavScene::CallHierarchyEmpty => hierarchy.awaiting_invocation(),
            NavScene::CallHierarchyError => hierarchy.has_no_symbol(),
            _ => {
                hierarchy.pending.is_empty()
                    && hierarchy.session.as_ref().is_some_and(|session| {
                        session.mode == call_hierarchy_scene_mode(kind)
                            && call_hierarchy_scene_child(session, kind).is_some_and(|key| {
                                session.tree().selected() == Some(key)
                                    && hierarchy.preview_ready(session, key)
                            })
                    })
            }
        }
    }
}

fn recent_location_presentation(kind: NavScene) -> Option<(&'static str, bool, usize)> {
    match kind {
        NavScene::RecentLocations => Some(("", false, 3)),
        NavScene::RecentLocationsFiltered => Some((RECENT_QUERY, false, 2)),
        NavScene::RecentLocationsTelex => Some((RECENT_MARK, true, 1)),
        NavScene::RecentLocationsEmpty => Some(("", false, 0)),
        NavScene::RecentLocationsChanged => Some(("", false, 2)),
        _ => None,
    }
}

impl Foundation {
    fn arrange_recent_locations_scene(
        &mut self,
        root: &Path,
        kind: NavScene,
        query: &str,
        marked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let empty = kind == NavScene::RecentLocationsEmpty;
        let changed_only = kind == NavScene::RecentLocationsChanged;
        if !self.language_server_settled() {
            return;
        }
        if self.recent_locations().is_none() {
            let doc = self.documents.active().unwrap();
            let buffer = doc.buffer.as_ref().unwrap();
            if !empty
                && !self
                    .active_outline()
                    .1
                    .is_some_and(|outline| outline.version == doc.version)
            {
                return;
            }
            let active = Location {
                key: doc.key().unwrap().clone(),
                byte: buffer
                    .to_string()
                    .find(METHOD)
                    .expect("outline scene method"),
            };
            // Arrange the disposable fixture's visits independently of the shell setup.
            self.history = Default::default();
            if !empty {
                let telex = root.join(RECENT_TELEX_FILE);
                let source =
                    std::fs::read_to_string(&telex).expect("recent locations Telex fixture");
                self.history.record_visit(Location {
                    key: tempest_project::DocumentKey::new(root.join(CALLERS_FILE))
                        .expect("recent location caller fixture"),
                    byte: 0,
                });
                let telex = Location {
                    key: tempest_project::DocumentKey::new(telex)
                        .expect("recent location Telex fixture"),
                    byte: source.find(RECENT_MARK).expect("marked text in fixture"),
                };
                if changed_only {
                    self.history.record_edit(telex, &Buffer::new(&source));
                    self.history.record_edit(active, buffer);
                } else {
                    self.history.record_visit(telex);
                    self.history.record_visit(active);
                }
            }
            self.open_recent_locations(window, cx);
        }
        if self.recent_locations().unwrap().changed_only != changed_only {
            self.open_recent_locations(window, cx);
        }
        let input = self.line_input.as_ref().unwrap();
        let text = input.text();
        if text != query || input.composition().is_some() != marked {
            let range = Some(0..text.encode_utf16().count());
            if marked {
                self.replace_and_mark_text_in_range(range, query, None, window, cx);
            } else {
                self.replace_text_in_range(range, query, window, cx);
            }
        }
        self.hold_scene_caret(cx);
    }

    fn recent_locations_scene_ready(
        &self,
        query: &str,
        marked: bool,
        count: usize,
        changed_only: bool,
    ) -> bool {
        self.language_server_settled()
            && self.line_input.as_ref().is_some_and(|input| {
                input.text() == query && input.composition().is_some() == marked
            })
            && self.recent_locations().is_some_and(|session| {
                session.changed_only == changed_only
                    && session.shown.len() == count
                    && session.shown.iter().all(|&index| {
                        matches!(session.entries[index].snippet, Snippet::Lines { .. })
                    })
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        outline_tests::{Harness, symbol},
        state::lsp::Event,
    };
    use gpui::TestAppContext;
    use serde_json::json;
    use tempest_lsp::progress::{Progress, Token};

    #[gpui::test]
    fn the_structure_filter_scenes_wait_for_the_requested_presentation(cx: &mut TestAppContext) {
        for kind in [
            NavScene::StructureFilter,
            NavScene::StructureFilterTelex,
            NavScene::StructureSorted,
        ] {
            let mut h = Harness::new(cx);
            let root = std::fs::canonicalize(&h.fixture.root).unwrap();
            let path = root.join(OUTLINE_FILE);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(
                &path,
                include_str!("../../../fixtures/ts-sample/src/navigation/outline.ts"),
            )
            .unwrap();
            h.answer(
                ".answer",
                json!([
                    symbol(
                        "NavigationLedger",
                        5,
                        0,
                        9,
                        vec![
                            symbol("ledgerBalance", 7, 1, 1, vec![]),
                            symbol("currentBalance", 6, 7, 8, vec![]),
                        ]
                    ),
                    symbol("NavigationReceipt", 11, 11, 13, vec![]),
                ]),
            );
            h.visual.update(|window, app| {
                h.owner.update(app, |view, cx| {
                    assert!(!view.nav_scene_ready(kind));
                    view.arrange_nav_scene(kind, &root, window, cx);
                });
            });
            h.until(|view| {
                view.documents
                    .active()
                    .is_some_and(|doc| doc.path == path && doc.buffer.is_some())
            });
            h.visual.update(|window, app| {
                h.owner.update(app, |view, cx| {
                    view.arrange_nav_scene(kind, &root, window, cx);
                    assert!(!view.nav_scene_ready(kind));
                });
            });
            h.until(|view| view.structure_presentation_ready() && view.lsp_status.has_progress());
            h.owner.update(&mut h.visual, |view, cx| {
                assert!(!view.nav_scene_ready(kind));
                // The fixture starts a progress token and leaves it open.
                view.receive_language_event(
                    view.lsp_epoch,
                    Event::Progress(Progress {
                        server: view.lsp_status.server.unwrap(),
                        token: Token::String("load".into()),
                        title: "Loading project".into(),
                        message: None,
                        percentage: None,
                        done: true,
                    }),
                    cx,
                );
            });
            h.owner.read_with(&h.visual, |view, _| {
                let tree = view.structure.model.visible();
                match kind {
                    NavScene::StructureFilter => {
                        assert_eq!(view.structure.filter.text(), "ret");
                        let class = tree.get(&tree.rows()[0].key).unwrap();
                        let method = tree.get(&tree.rows()[1].key).unwrap();
                        assert_eq!(class.name, "NavigationLedger");
                        assert!(class.positions.is_empty());
                        assert_eq!(method.name, "currentBalance");
                        assert!(!method.positions.is_empty());
                    }
                    NavScene::StructureFilterTelex => {
                        assert_eq!(view.structure.filter.composition().unwrap().text, "tiế");
                        assert!(view.structure_filter_focused());
                    }
                    NavScene::StructureSorted => {
                        assert!(view.structure.model.options.sort_alphabetically);
                        assert!(!view.structure.model.options.show_fields);
                        assert_eq!(tree.len(), 3);
                    }
                    _ => unreachable!(),
                }
            });
            h.close();
        }
    }

    #[gpui::test]
    fn the_breadcrumb_scenes_wait_for_the_method_path_and_settled_server(cx: &mut TestAppContext) {
        for (kind, placement, selector) in [
            (
                NavScene::BreadcrumbsBottom,
                Placement::Bottom,
                "breadcrumbs-bottom",
            ),
            (NavScene::BreadcrumbsTop, Placement::Top, "breadcrumbs-top"),
        ] {
            let mut h = Harness::with_default_settings(cx);
            let root = std::fs::canonicalize(&h.fixture.root).unwrap();
            let path = root.join(OUTLINE_FILE);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(
                &path,
                include_str!("../../../fixtures/ts-sample/src/navigation/outline.ts"),
            )
            .unwrap();
            h.answer(
                ".answer",
                json!([symbol(
                    "NavigationLedger",
                    5,
                    0,
                    9,
                    vec![symbol(METHOD, 6, 7, 8, vec![])],
                )]),
            );
            h.owner.update(&mut h.visual, |view, cx| {
                let mut settings = view.settings.clone();
                settings.breadcrumbs_placement = placement;
                view.apply_settings(Ok(settings), cx);
            });
            let arrange = |h: &mut Harness| {
                h.visual.update(|window, app| {
                    h.owner.update(app, |view, cx| {
                        view.arrange_nav_scene(kind, &root, window, cx);
                        assert!(!view.nav_scene_ready(kind));
                    });
                });
            };
            arrange(&mut h);
            h.until(|view| {
                view.documents.active().is_some_and(|doc| doc.path == path)
                    && view.active_outline().0 == Status::Ready
                    && view.lsp_status.has_progress()
            });
            arrange(&mut h);
            h.until(|view| view.breadcrumb_path_ready(METHOD));
            h.owner.update(&mut h.visual, |view, cx| {
                assert!(!view.nav_scene_ready(kind));
                view.receive_language_event(
                    view.lsp_epoch,
                    Event::Progress(Progress {
                        server: view.lsp_status.server.unwrap(),
                        token: Token::String("load".into()),
                        title: "Loading project".into(),
                        message: None,
                        percentage: None,
                        done: true,
                    }),
                    cx,
                );
                assert!(view.nav_scene_ready(kind));
                view.select_at(0, false, false, cx);
                assert!(!view.nav_scene_ready(kind));
            });
            h.until(|view| !view.breadcrumb_path_ready(METHOD));
            arrange(&mut h);
            h.until(|view| view.nav_scene_ready(kind));
            assert!(h.visual.debug_bounds(selector).is_some());
            assert!(h.visual.debug_bounds("breadcrumb-currentBalance").is_some());
            h.close();
        }
    }

    #[gpui::test]
    fn the_sibling_scene_waits_for_a_painted_crumb_and_an_open_picker(cx: &mut TestAppContext) {
        let kind = NavScene::BreadcrumbsSiblings;
        let mut h = Harness::with_default_settings(cx);
        let root = h.fixture.root.canonicalize().unwrap();
        let path = root.join(OUTLINE_FILE);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            include_str!("../../../fixtures/ts-sample/src/navigation/outline.ts"),
        )
        .unwrap();
        h.answer(
            ".answer",
            json!([symbol(
                "NavigationLedger",
                5,
                0,
                9,
                vec![
                    symbol("ledgerBalance", 7, 1, 1, vec![]),
                    symbol("creditLedger", 6, 3, 5, vec![]),
                    symbol(METHOD, 6, 7, 8, vec![]),
                ],
            )]),
        );
        h.owner.update(&mut h.visual, |view, cx| {
            let mut settings = view.settings.clone();
            settings.breadcrumbs_placement = Placement::Top;
            view.apply_settings(Ok(settings), cx);
        });
        let arrange = |h: &mut Harness| {
            h.visual.update(|window, app| {
                h.owner.update(app, |view, cx| {
                    view.arrange_nav_scene(kind, &root, window, cx);
                    view.nav_scene_ready(kind)
                })
            })
        };
        assert!(!arrange(&mut h));
        h.until(|view| {
            view.documents.active().is_some_and(|doc| doc.path == path)
                && view.active_outline().0 == Status::Ready
                && view.lsp_status.has_progress()
        });
        assert!(!arrange(&mut h));
        h.until(|view| view.breadcrumb_path_ready(METHOD));
        assert!(!arrange(&mut h));
        h.owner.update(&mut h.visual, |view, cx| {
            assert!(view.popup.is_none());
            view.receive_language_event(
                view.lsp_epoch,
                Event::Progress(Progress {
                    server: view.lsp_status.server.unwrap(),
                    token: Token::String("load".into()),
                    title: "Loading project".into(),
                    message: None,
                    percentage: None,
                    done: true,
                }),
                cx,
            );
            assert!(!view.nav_scene_ready(kind));
        });
        assert!(arrange(&mut h));
        h.until(|view| view.nav_scene_ready(kind));
        h.owner.read_with(&h.visual, |view, _| {
            let popup = view.popup.as_ref().unwrap();
            assert_eq!(popup.state.selected, Some(2));
            assert_eq!(popup.symbols.as_ref().unwrap().rows[2].name, METHOD);
        });
        h.visual.update(|window, app| {
            window.refresh();
            window.draw(app).clear(app);
        });
        let crumb = h.visual.debug_bounds("breadcrumb-currentBalance").unwrap();
        let picker = h.visual.debug_bounds("picker-panel").unwrap();
        assert_eq!(picker.top(), crumb.bottom());
        h.close();
    }
}

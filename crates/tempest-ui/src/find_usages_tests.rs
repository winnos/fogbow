use crate::{
    find_window::{Focus, status_text},
    foundation::Foundation,
    state::{
        actions::ActionId,
        find_results::{GroupKind, RowKey, Source, Status},
        find_usages::Scope,
        lsp::tests::{Fixture, runtime},
        theme::Appearance,
    },
    theme_adapter::ThemeAdapter,
};
use gpui::{Context, Entity, EntityInputHandler, TestAppContext, VisualTestContext, Window};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tempest_scopes::{CONFIG_PATH, ScopeFile, ScopeRef};
use tempest_text::{Change, EditKind, SelectionSet, Transaction};

const ORIGIN: &str = "let count = 0;\ncount++;\n";
const REFERENCES: &str = "textDocument/references";

struct Workbench {
    fixture: Fixture,
    owner: Entity<Foundation>,
    visual: VisualTestContext,
}

impl Workbench {
    fn open(cx: &mut TestAppContext, references: bool) -> Self {
        cx.executor().allow_parking();
        let mut fixture = Fixture::new(false);
        fixture.environment.request_timeout = Duration::from_secs(15);
        let source = std::fs::read_to_string(&fixture.server)
            .unwrap()
            .replace(
                "capabilities={}",
                if references {
                    "capabilities={'referencesProvider':True}"
                } else {
                    "capabilities={}"
                },
            )
            .replace(
                "while True:\n    length = None",
                "held_reference = None\nwhile True:\n    length = None",
            )
            .replace(
                "    if method == 'shutdown':",
                r#"    if method == 'textDocument/references':
        answer = json.load(open(log + '.answer'))
        if isinstance(answer, dict) and 'hold' in answer:
            held_reference = dict(id=message['id'], result=answer['hold'])
        elif isinstance(answer, dict):
            send(dict(id=message['id'], error=answer))
        else:
            send(dict(id=message['id'], result=answer))
    if method == 'textDocument/didChange' and held_reference is not None:
        send(held_reference)
        held_reference = None
    if method == 'shutdown':"#,
            );
        std::fs::write(&fixture.server, source).unwrap();
        let path = fixture.root.join("origin.ts");
        std::fs::write(&path, ORIGIN).unwrap();
        std::fs::write(fixture.log.with_extension("jsonl.answer"), "[]").unwrap();
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
            crate::theme_adapter::register_fonts(app);
            app.bind_keys(crate::actions::key_bindings(app));
        });
        let window = cx.add_window(|window, cx| {
            let mut view = Foundation::new(window, cx);
            view.lsp_environment = fixture.environment.clone();
            view.open_project(fixture.root.clone(), cx);
            view.begin_folder_trust(fixture.temp.path().join("trust"), cx);
            view.open_document(path, cx);
            view.focus_editor(window, cx);
            view
        });
        let mut work = Self {
            fixture,
            owner: window.root(cx).unwrap(),
            visual: VisualTestContext::from_window(window.into(), cx),
        };
        work.until(|work| work.read(Foundation::trust_dialog_visible));
        work.update(|view, _, cx| view.answer_folder_trust(true, cx));
        work.until(|work| work.read(|view| view.action_context().server_ready));
        work.update(|view, window, cx| {
            view.documents
                .get_mut(view.documents.active.unwrap())
                .unwrap()
                .selections = SelectionSet::caret(4);
            window.activate_window();
            cx.notify();
        });
        work.visual.run_until_parked();
        work
    }

    fn read<R>(&self, read: impl FnOnce(&Foundation) -> R) -> R {
        self.owner.read_with(&self.visual, |view, _| read(view))
    }

    fn update<R>(
        &mut self,
        update: impl FnOnce(&mut Foundation, &mut Window, &mut Context<Foundation>) -> R,
    ) -> R {
        self.visual
            .update(|window, cx| self.owner.update(cx, |view, cx| update(view, window, cx)))
    }

    fn keys(&mut self, keys: &str) {
        self.visual.simulate_keystrokes(keys);
        self.visual.run_until_parked();
    }

    #[track_caller]
    fn until(&mut self, ready: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(12);
        loop {
            self.visual
                .executor()
                .advance_clock(Duration::from_millis(32));
            self.visual.run_until_parked();
            if ready(self) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "Find Usages did not settle: {}",
                self.status()
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn done(&mut self) {
        self.until(|work| {
            work.read(|view| {
                view.find_window.window.active().is_some_and(|tab| {
                    matches!(tab.run.status, Status::Done(_) | Status::Failed(_))
                })
            })
        });
    }

    fn status(&self) -> String {
        self.read(|view| {
            view.find_window
                .window
                .active()
                .map(|tab| status_text(tab, false))
                .unwrap_or_default()
        })
    }

    fn answer(&self, answer: Value) {
        std::fs::write(
            self.fixture.log.with_extension("jsonl.answer"),
            answer.to_string(),
        )
        .unwrap();
    }

    fn requests(&self) -> Vec<Value> {
        self.fixture
            .messages()
            .into_iter()
            .filter(|message| message["method"] == REFERENCES)
            .collect()
    }

    fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.fixture.root.join(name);
        std::fs::write(&path, text).unwrap();
        path.canonicalize().unwrap()
    }

    fn edit(&mut self, range: std::ops::Range<usize>, text: &str) {
        self.update(|view, _, cx| {
            let doc = view
                .documents
                .get_mut(view.documents.active.unwrap())
                .unwrap();
            let tx = Transaction::new(
                vec![Change::new(range, text)],
                doc.selections.clone(),
                SelectionSet::caret(0),
            );
            doc.apply(&tx, EditKind::Isolated, Duration::ZERO).unwrap();
            view.sync_language_server(cx);
            cx.notify();
        });
    }

    fn select_group_hit(&mut self, kind: GroupKind) {
        self.update(|view, _, cx| {
            let tab = view.find_window.window.active().unwrap();
            let index = tab.tree.index_of(&RowKey::Group(kind)).unwrap() + 2;
            view.select_find_row(index, cx);
        });
    }

    fn install_scopes(&mut self, contents: &str) {
        let config = self.fixture.root.join(CONFIG_PATH);
        std::fs::create_dir_all(config.parent().unwrap()).unwrap();
        std::fs::write(config, contents).unwrap();
        let file = ScopeFile::load(&self.fixture.root);
        self.update(|view, _, cx| view.install_scopes(file, &[], cx));
        self.visual.run_until_parked();
    }

    fn choose_origin_scope(&mut self) {
        let button = self.visual.debug_bounds("find-usages-scope").unwrap();
        self.visual
            .simulate_click(button.center(), gpui::Modifiers::default());
        self.visual.run_until_parked();
        self.read(|view| {
            let picker = view.scope_picker().unwrap();
            assert_eq!(picker.site, crate::scope_picker::Site::Usages);
            assert_eq!(picker.rows[0].label, "All places");
        });
        self.visual.simulate_input("Origin only");
        self.keys("enter");
        self.done();
        self.read(|view| {
            let tab = view.find_window.window.active().unwrap();
            assert!(matches!(&tab.source, Source::Usages(query)
                if query.scope == Scope::Named(ScopeRef::User("Origin only".into()))));
            assert_eq!(tab.tree.counts(), (1, 1));
            assert_eq!(tab.tree.files().next().unwrap().label.as_ref(), "origin.ts");
            assert!(view.find_window_focused());
        });
    }
}

fn work_with_two_usages(cx: &mut TestAppContext) -> Workbench {
    let mut work = Workbench::open(cx, true);
    work.install_scopes(r#"{"scopes":[{"name":"Origin only","pattern":"origin.ts"}]}"#);
    let origin = work.fixture.root.join("origin.ts");
    let other = work.write("other.ts", "void count;");
    work.answer(json!([location(&origin, 1, 0), location(&other, 0, 5)]));
    work.keys("alt-f7");
    work.done();
    assert_eq!(work.status(), "2 usages in 2 files");
    work
}

#[gpui::test]
fn the_usages_header_opens_the_picker_and_regroups_without_a_request(cx: &mut TestAppContext) {
    let mut work = work_with_two_usages(cx);
    work.choose_origin_scope();
    assert_eq!(work.requests().len(), 1);
}

#[gpui::test]
fn usages_fall_back_to_project_files_when_the_scope_is_deleted(cx: &mut TestAppContext) {
    let mut work = work_with_two_usages(cx);
    work.choose_origin_scope();
    work.install_scopes(r#"{"scopes":[]}"#);
    work.done();
    work.read(|view| {
        let tab = view.find_window.window.active().unwrap();
        assert!(
            matches!(&tab.source, Source::Usages(query) if query.scope == Scope::PROJECT_FILES)
        );
        assert_eq!(tab.tree.counts(), (2, 2));
    });
    assert_eq!(work.requests().len(), 1);
}

#[gpui::test]
fn changed_files_usages_without_git_fall_back_to_project_files(cx: &mut TestAppContext) {
    let mut work = work_with_two_usages(cx);
    work.update(|view, _, cx| {
        view.set_find_usage_scope(
            Scope::Named(ScopeRef::BuiltIn(tempest_scopes::BuiltIn::ChangedFiles)),
            cx,
        );
    });
    work.done();
    work.read(|view| {
        let tab = view.find_window.window.active().unwrap();
        let Source::Usages(query) = &tab.source else {
            panic!("expected usages")
        };
        assert_eq!(query.scope, Scope::PROJECT_FILES);
        assert_eq!(tab.tree.counts(), (2, 2));
    });
    assert_eq!(work.requests().len(), 1);
}

#[gpui::test]
fn usages_fall_back_to_project_files_when_the_scope_becomes_invalid(cx: &mut TestAppContext) {
    let mut work = work_with_two_usages(cx);
    work.choose_origin_scope();
    work.install_scopes(r#"{"scopes":[{"name":"Origin only","pattern":"origin.ts && ("}]}"#);
    work.done();
    work.read(|view| {
        let tab = view.find_window.window.active().unwrap();
        assert!(
            matches!(&tab.source, Source::Usages(query) if query.scope == Scope::PROJECT_FILES)
        );
        assert_eq!(tab.tree.counts(), (2, 2));
    });
    assert_eq!(work.requests().len(), 1);
}

#[gpui::test]
fn usages_follow_a_renamed_scope_and_keep_its_filter(cx: &mut TestAppContext) {
    let mut work = work_with_two_usages(cx);
    work.choose_origin_scope();
    let config = work.fixture.root.join(CONFIG_PATH);
    std::fs::write(
        &config,
        r#"{"scopes":[{"name":"Origin file","pattern":"origin.ts"}]}"#,
    )
    .unwrap();
    let file = ScopeFile::load(&work.fixture.root);
    let renames = [("Origin only".to_owned(), "Origin file".to_owned())];
    work.update(|view, _, cx| view.install_scopes(file, &renames, cx));
    work.visual.run_until_parked();
    work.done();
    work.read(|view| {
        let tab = view.find_window.window.active().unwrap();
        assert!(matches!(&tab.source, Source::Usages(query)
            if query.scope == Scope::Named(ScopeRef::User("Origin file".into()))));
        assert_eq!(tab.tree.counts(), (1, 1));
        assert_eq!(tab.tree.files().next().unwrap().label.as_ref(), "origin.ts");
    });
    assert_eq!(work.requests().len(), 1);
}

#[gpui::test]
fn usages_refilter_when_the_selected_scopes_pattern_changes(cx: &mut TestAppContext) {
    let mut work = work_with_two_usages(cx);
    work.choose_origin_scope();
    work.install_scopes(r#"{"scopes":[{"name":"Origin only","pattern":"other.ts"}]}"#);
    work.done();
    work.read(|view| {
        let tab = view.find_window.window.active().unwrap();
        assert!(matches!(&tab.source, Source::Usages(query)
            if query.scope == Scope::Named(ScopeRef::User("Origin only".into()))));
        assert_eq!(tab.tree.counts(), (1, 1));
        assert_eq!(tab.tree.files().next().unwrap().label.as_ref(), "other.ts");
    });
    assert_eq!(work.requests().len(), 1);
}

impl Drop for Workbench {
    fn drop(&mut self) {
        if let Some(session) = self.owner.update(&mut self.visual, |view, _| {
            view.take_language_server_for_shutdown()
        }) {
            runtime().block_on(session.shutdown());
        }
    }
}

fn location(path: &Path, line: usize, character: usize) -> Value {
    json!({"uri":tempest_lsp::sync::path_to_uri(path).unwrap(), "range":{
        "start":{"line":line,"character":character}, "end":{"line":line,"character":character+5}
    }})
}

#[gpui::test]
fn visual_review_usage_groups_show_disclosure_glyphs_in_both_states(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, true);
    let origin = work.fixture.root.join("origin.ts");
    let read = work.write("read.ts", "void count;\n");
    let import = work.write("import.ts", "import { count } from './origin';\n");
    let other = work.write("other.ts", "count");
    std::fs::write(&other, [0xff]).unwrap();
    work.answer(json!([
        location(&read, 0, 5),
        location(&origin, 1, 0),
        location(&import, 0, 9),
        location(&other, 0, 0),
    ]));
    work.keys("alt-f7");
    work.done();
    work.keys("cmd--");

    for (kind, collapsed, expanded) in [
        (
            GroupKind::Read,
            "find-chevron-collapsed-0",
            "find-chevron-expanded-0",
        ),
        (
            GroupKind::Write,
            "find-chevron-collapsed-1",
            "find-chevron-expanded-1",
        ),
        (
            GroupKind::Import,
            "find-chevron-collapsed-2",
            "find-chevron-expanded-2",
        ),
        (
            GroupKind::Other,
            "find-chevron-collapsed-3",
            "find-chevron-expanded-3",
        ),
    ] {
        work.read(|view| {
            assert_eq!(
                view.find_window
                    .window
                    .active()
                    .unwrap()
                    .tree
                    .group_count(kind),
                1
            );
        });
        let icon = work
            .visual
            .debug_bounds(collapsed)
            .unwrap_or_else(|| panic!("missing collapsed {kind:?} chevron"));
        work.visual
            .simulate_click(icon.center(), gpui::Modifiers::default());
        work.visual.run_until_parked();
        assert_eq!(work.visual.debug_bounds(expanded), Some(icon));
        work.keys("cmd--");
    }
}

#[gpui::test]
fn visual_review_usages_selection_fills_the_tree_width(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, true);
    let origin = work.fixture.root.join("origin.ts");
    work.answer(json!([location(&origin, 1, 0)]));
    work.keys("alt-f7");
    work.done();
    work.select_group_hit(GroupKind::Write);
    work.visual.run_until_parked();
    crate::find_window::tests::assert_full_width_selection(&mut work.visual, "find-result-2");
}

#[gpui::test]
fn alt_f7_groups_all_places_and_jumps_with_enter_and_f4(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, true);
    let origin = work.fixture.root.join("origin.ts");
    let import = work.write("import.ts", "import { count } from './origin';\n");
    let dependency = work.write("node_modules/read.ts", "console.log(count);\n");
    let external = work.write("../outside.ts", "void count;\n");
    work.answer(json!([
        location(&origin, 1, 0),
        location(&import, 0, 9),
        location(&dependency, 0, 12),
        location(&external, 0, 5),
    ]));
    work.keys("alt-f7");
    work.done();
    assert_eq!(work.status(), "4 usages in 4 files");
    work.read(|view| {
        let tab = view.find_window.window.active().unwrap();
        assert!(view.find_window_focused());
        assert_eq!(view.find_window.focus, Focus::Tree);
        let Source::Usages(query) = &tab.source else {
            panic!("expected usage tab")
        };
        assert_eq!(query.symbol, "count");
        assert_eq!(query.scope, crate::state::find_usages::Scope::AllPlaces);
        assert_eq!(tab.tree.group_count(GroupKind::Read), 2);
        assert_eq!(tab.tree.group_count(GroupKind::Write), 1);
        assert_eq!(tab.tree.group_count(GroupKind::Import), 1);
        assert_eq!(
            tab.tree
                .files()
                .map(|file| file.occurrences.len())
                .collect::<Vec<_>>(),
            [1, 1, 1, 1]
        );
    });
    assert_eq!(
        work.requests()[0]["params"]["context"]["includeDeclaration"],
        false
    );
    work.select_group_hit(GroupKind::Write);
    work.until(|work| {
        work.read(|view| {
            view.find_window
                .preview
                .source
                .as_ref()
                .is_some_and(Result::is_ok)
        })
    });
    work.keys("enter");
    work.read(|view| {
        let doc = view.documents.active().unwrap();
        assert!(view.editor_focused());
        assert_eq!(doc.selections.selections[0].range(), 15..20);
    });
    work.update(|view, window, cx| view.focus_find_window(Focus::Tree, window, cx));
    work.select_group_hit(GroupKind::Import);
    work.keys("f4");
    work.until(|work| {
        work.read(|view| {
            view.documents
                .active()
                .is_some_and(|doc| doc.path == import)
        })
    });
    work.read(|view| {
        assert!(view.editor_focused());
        assert_eq!(
            view.documents.active().unwrap().selections.selections[0].range(),
            9..14
        );
    });
}

#[gpui::test]
fn empty_error_and_unsupported_replies_offer_rerun(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, true);
    work.keys("alt-f7");
    work.done();
    assert_eq!(work.status(), "No usages of ‘count’ found");
    for (code, message, status) in [
        (
            -32601,
            "method unavailable",
            "Find usages is not supported by this server",
        ),
        (-32603, "reference query failed", "reference query failed"),
    ] {
        work.answer(json!({"code":code,"message":message}));
        work.keys("cmd-r");
        work.done();
        assert_eq!(work.status(), status);
        assert!(work.read(|view| {
            ActionId::RerunFind
                .spec()
                .enabled(&view.action_context(), true)
        }));
    }
    assert_eq!(work.requests().len(), 3);
}

#[gpui::test]
fn unsupported_capability_disables_find_usages(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, false);
    work.keys("alt-f7");
    assert!(work.read(|view| view.find_window.window.active().is_none()));
    assert!(!work.read(|view| {
        ActionId::FindUsages
            .spec()
            .enabled(&view.action_context(), true)
    }));
    assert!(work.requests().is_empty());
}

#[gpui::test]
fn rerun_follows_the_symbol_after_an_edit_above_it(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, true);
    work.keys("alt-f7");
    work.done();
    let tab = work.read(|view| view.find_window.window.active().unwrap().id);
    work.edit(0..0, "// A line above the symbol\n");
    work.keys("cmd-r");
    work.done();
    assert_eq!(work.status(), "No usages of ‘count’ found");
    assert_eq!(
        work.read(|view| view.find_window.window.active().unwrap().id),
        tab
    );
    let requests = work.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        requests[0]["params"]["position"],
        json!({"line":0,"character":4})
    );
    assert_eq!(
        requests[1]["params"]["position"],
        json!({"line":1,"character":4})
    );
    let source = "// A line above the symbol\n".len() + 4;
    work.edit(source..source + 5, "other");
    work.keys("cmd-r");
    work.done();
    assert_eq!(work.status(), "The symbol moved — press ⌥F7 on it again");
    assert_eq!(work.requests().len(), 2);
}

#[gpui::test]
fn closing_or_replacing_a_usages_tab_cancels_its_request(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, true);
    work.answer(json!({"hold":[]}));
    work.keys("alt-f7");
    work.until(|work| work.requests().len() == 1);
    let pinned = work.update(|view, window, cx| {
        let id = view.find_window.window.active().unwrap().id;
        view.toggle_find_pin(id, window, cx);
        view.open_find_in_files(window, cx);
        id
    });
    work.keys("alt-f7");
    work.until(|work| work.requests().len() == 2);
    let replaced_request = work.requests()[1]["id"].clone();
    work.update(|view, window, cx| view.open_find_in_files(window, cx));
    work.until(|work| {
        work.fixture.messages().iter().any(|message| {
            message["method"] == "$/cancelRequest" && message["params"]["id"] == replaced_request
        })
    });
    work.keys("alt-f7");
    work.until(|work| work.requests().len() == 3);
    let closed_request = work.requests()[2]["id"].clone();
    work.keys("cmd-w");
    work.until(|work| {
        work.fixture.messages().iter().any(|message| {
            message["method"] == "$/cancelRequest" && message["params"]["id"] == closed_request
        })
    });
    work.read(|view| {
        let tabs = &view.find_window.window.sessions;
        assert_eq!(tabs.len(), 1);
        assert_eq!(tabs[0].id, pinned);
        assert!(tabs[0].pinned);
    });
}

#[gpui::test]
fn an_answer_for_an_edited_origin_does_not_populate_the_tree(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, true);
    work.visual.update(|_, cx| {
        use crate::state::keymap::{Keymap, load};
        let custom = load(
            &Keymap::default(),
            Some(r#"[{"key":"cmd-j","action":"RerunFind"}]"#),
        );
        crate::actions::install_keymap(custom, |_| {}, cx);
    });
    let target = location(&work.fixture.root.join("origin.ts"), 1, 0);
    work.answer(json!({"hold":[target]}));
    work.keys("alt-f7");
    work.until(|work| work.requests().len() == 1);
    work.edit(0..0, "// stale\n");
    work.done();
    assert_eq!(work.status(), "The file changed — press ⌘J to search again");
    assert!(work.read(|view| view.find_window.window.active().unwrap().tree.is_empty()));
}

#[gpui::test]
fn opening_a_changed_usage_does_not_jump_to_the_old_line(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, true);
    let path = work.write("usage.ts", "// line above\ncount++;\n");
    work.answer(json!([location(&path, 1, 0)]));
    work.keys("alt-f7");
    work.done();
    work.select_group_hit(GroupKind::Write);
    std::fs::write(&path, "// line above\nother++;\ncount++;\n").unwrap();
    work.keys("enter");
    work.until(|work| {
        work.read(|view| {
            view.documents
                .active()
                .is_some_and(|doc| doc.path == path && doc.buffer.is_some())
        })
    });
    work.read(|view| {
        let active = view.documents.active().unwrap();
        assert_eq!(active.selections.selections[0].head, 0);
        assert_eq!(view.dialog.as_ref().unwrap().title, "Usage is stale");
        let session = view.find_window.window.active().unwrap();
        let Some(RowKey::Occurrence(key)) = &session.selected else {
            panic!("expected a usage row");
        };
        assert!(session.stale_usages.contains(key));
    });
}

#[gpui::test]
fn editing_an_open_target_while_references_are_in_flight_makes_the_row_stale(
    cx: &mut TestAppContext,
) {
    let mut work = Workbench::open(cx, true);
    let path = work.write("usage.ts", "// line above\ncount++;\n");
    let origin = work.read(|view| view.documents.active.unwrap());
    work.update(|view, _, cx| view.open_document(path.clone(), cx));
    work.until(|work| work.read(|view| view.documents_ready()));
    work.answer(json!({"hold":[location(&path, 1, 0)]}));
    work.update(|view, window, cx| {
        view.documents.switch(origin);
        view.documents.get_mut(origin).unwrap().selections = SelectionSet::caret(4);
        view.focus_editor(window, cx);
        view.find_usages(window, cx);
    });
    work.until(|work| work.requests().len() == 1);
    work.update(|view, _, cx| {
        let doc = view
            .documents
            .tabs
            .iter_mut()
            .find(|doc| doc.path == path)
            .unwrap();
        let tx = Transaction::new(
            vec![Change::new(14..19, "other")],
            doc.selections.clone(),
            SelectionSet::caret(0),
        );
        doc.apply(&tx, EditKind::Isolated, Duration::ZERO).unwrap();
        view.sync_language_server(cx);
    });
    work.done();
    work.select_group_hit(GroupKind::Write);
    work.keys("enter");
    work.read(|view| {
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.path, path);
        assert_eq!(doc.selections.selections[0].head, 0);
        assert_eq!(view.dialog.as_ref().unwrap().title, "Usage is stale");
    });
}

#[gpui::test]
fn stale_reference_before_classification_is_rejected_in_the_tree(cx: &mut TestAppContext) {
    assert_stale_reference(cx, false, false);
}

#[gpui::test]
fn stale_reference_before_classification_is_rejected_in_the_popup(cx: &mut TestAppContext) {
    assert_stale_reference(cx, true, false);
}

#[gpui::test]
fn unreadable_reference_is_rejected_in_the_tree_after_the_file_recovers(cx: &mut TestAppContext) {
    assert_stale_reference(cx, false, true);
}

#[gpui::test]
fn unreadable_reference_is_rejected_in_the_popup_after_the_file_recovers(cx: &mut TestAppContext) {
    assert_stale_reference(cx, true, true);
}

fn assert_stale_reference(cx: &mut TestAppContext, popup: bool, unreadable: bool) {
    let mut work = Workbench::open(cx, true);
    let original = "// line above\ncount++;\n";
    let path = work.write("usage.ts", original);
    let target = location(&path, 1, 0);
    if unreadable {
        std::fs::write(&path, [0xff]).unwrap();
    } else {
        std::fs::write(&path, "// line above\nother++;\ncount++;\n").unwrap();
    }
    work.answer(json!([target]));
    if popup {
        work.keys("cmd-alt-f7");
        work.until(|work| {
            work.read(|view| {
                view.popup
                    .as_ref()
                    .and_then(|popup| popup.usages.as_ref())
                    .is_some_and(|usages| !usages.rows.is_empty())
            })
        });
    } else {
        work.keys("alt-f7");
        work.done();
        work.select_group_hit(if unreadable {
            GroupKind::Other
        } else {
            GroupKind::Write
        });
    }
    if unreadable {
        std::fs::write(&path, original).unwrap();
    }
    work.keys("enter");
    work.until(|work| {
        work.read(|view| {
            view.dialog.is_some() || view.documents.active().is_some_and(|doc| doc.path == path)
        })
    });
    work.read(|view| {
        assert_eq!(
            view.dialog.as_ref().map(|dialog| dialog.title.as_str()),
            Some("Usage is stale")
        );
        assert_ne!(view.documents.active().unwrap().path, path);
        if !popup {
            let session = view.find_window.window.active().unwrap();
            let Some(RowKey::Occurrence(key)) = &session.selected else {
                panic!("expected a usage row");
            };
            assert!(session.stale_usages.contains(key));
        }
    });
}

#[gpui::test]
fn alt_f7_commits_marked_text_before_identifying_the_symbol(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, true);
    work.update(|view, window, cx| {
        view.replace_and_mark_text_in_range(Some(4..9), "tiếng", None, window, cx);
        assert!(view.composition().is_some());
    });
    work.keys("alt-f7");
    work.done();
    assert_eq!(work.status(), "No usages of ‘tiếng’ found");
    work.read(|view| assert!(view.composition().is_none()));
}

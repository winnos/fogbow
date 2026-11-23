use crate::{
    foundation::Foundation,
    state::{
        lsp::tests::{Fixture, runtime},
        symbols::Status,
        theme::Appearance,
    },
    theme_adapter::ThemeAdapter,
};
use gpui::{Entity, EntityInputHandler, TestAppContext, VisualTestContext};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

struct Harness {
    fixture: Fixture,
    owner: Entity<Foundation>,
    v: VisualTestContext,
}
fn symbol(name: &str, kind: u32, start: u32, end: u32, children: Vec<Value>) -> Value {
    json!({"name":name,"kind":kind,"range":{"start":{"line":start,"character":0},"end":{"line":end,"character":20}},"selectionRange":{"start":{"line":start,"character":6},"end":{"line":start,"character":7}},"children":children})
}
impl Harness {
    fn new(cx: &mut TestAppContext) -> Self {
        cx.executor().allow_parking();
        let mut fixture = Fixture::new(false);
        fixture.environment.log = None;
        let source=std::fs::read_to_string(&fixture.server).unwrap()
            .replace("capabilities={}","capabilities={'documentSymbolProvider':True,'workspaceSymbolProvider':True}")
            .replace("    if method == 'shutdown':",r#"    if method in ('textDocument/documentSymbol', 'workspace/symbol'):
        mode=open(log+'.mode').read() if os.path.exists(log+'.mode') else 'normal'
        if mode == 'error': send(dict(id=message['id'],error=dict(code=-32603,message='symbol error')))
        elif mode == 'closed': sys.exit(0)
        elif mode != 'timeout':
            with open(log+'.answer') as answer: result=json.load(answer)
            send(dict(id=message['id'],result=result))
    if method == 'shutdown':"#);
        std::fs::write(&fixture.server, source).unwrap();
        std::fs::write(
            format!("{}.answer", fixture.log.display()),
            serde_json::to_vec(&vec![
                symbol(
                    "Outer",
                    5,
                    0,
                    3,
                    vec![
                        symbol("doSomethingUseful", 6, 1, 1, vec![]),
                        symbol("dashboardSummary", 6, 2, 2, vec![]),
                    ],
                ),
                symbol("tiếng", 13, 4, 4, vec![]),
            ])
            .unwrap(),
        )
        .unwrap();
        let path = fixture.root.join("a.ts");
        std::fs::write(&path,"class Outer {\nconst doSomethingUseful = 1;\nconst dashboardSummary = 1;\n}\nconst tiếng = 1;\n").unwrap();
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
            crate::theme_adapter::register_fonts(app);
            app.bind_keys(crate::actions::key_bindings(app));
        });
        let window = cx.add_window(|window, cx| {
            let mut view = Foundation::new(window, cx);
            view.lsp_environment = fixture.environment.clone();
            view.open_project(std::fs::canonicalize(&fixture.root).unwrap(), cx);
            view.begin_folder_trust(fixture.temp.path().join("trust"), cx);
            view.open_document(path, cx);
            view.focus_editor(window, cx);
            view
        });
        let owner = window.root(cx).unwrap();
        let mut h = Self {
            fixture,
            owner,
            v: VisualTestContext::from_window(window.into(), cx),
        };
        h.until(|v| v.trust_dialog_visible());
        h.owner
            .update(&mut h.v, |view, cx| view.answer_folder_trust(true, cx));
        h.until(|v| v.language_server_ready());
        h
    }
    fn mode(&self, mode: &str) {
        std::fs::write(format!("{}.mode", self.fixture.log.display()), mode).unwrap();
    }
    fn answer(&self, value: Value) {
        std::fs::write(
            format!("{}.answer", self.fixture.log.display()),
            serde_json::to_vec(&value).unwrap(),
        )
        .unwrap();
    }
    fn until(&mut self, ready: impl Fn(&Foundation) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            self.v.run_until_parked();
            if self.owner.read_with(&self.v, |view, _| ready(view)) {
                return;
            }
            assert!(Instant::now() < deadline, "symbol integration timeout");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    fn open(&mut self) {
        self.v.simulate_keystrokes("cmd-shift-o");
        self.until(|v| v.popup.is_some());
    }
    fn settled(&mut self) {
        self.until(|v| {
            v.popup
                .as_ref()
                .and_then(|p| p.symbols.as_ref())
                .is_some_and(|s| {
                    matches!(
                        s.status,
                        Status::Ready | Status::Empty | Status::Unavailable
                    ) && !s.request_running
                        && !s.filter_running
                })
        });
    }
    fn names(&self) -> Vec<String> {
        self.owner.read_with(&self.v, |view, _| {
            let p = &view.popup.as_ref().unwrap().state;
            p.filtered
                .iter()
                .map(|m| p.items[m.index].text.clone())
                .collect()
        })
    }
    fn query(&self) -> String {
        self.owner
            .read_with(&self.v, |view, _| view.line_input.as_ref().unwrap().text())
    }
    fn filtered(&mut self, text: &str) {
        self.v.simulate_input(text);
        self.until(|v| v.popup.as_ref().is_some_and(|p| p.state.query() == text));
    }
    fn close(&mut self) {
        let session = self
            .owner
            .update(&mut self.v, |v, _| v.take_language_server_for_shutdown())
            .unwrap();
        runtime().block_on(session.shutdown());
    }
}

#[gpui::test]
fn file_structure_lists_symbols_in_document_order_with_indentation(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.open();
    h.settled();
    assert_eq!(
        h.names(),
        ["Outer", "doSomethingUseful", "dashboardSummary", "tiếng"]
    );
    h.owner.read_with(&h.v, |v, _| {
        assert_eq!(
            v.popup
                .as_ref()
                .unwrap()
                .symbols
                .as_ref()
                .unwrap()
                .rows
                .iter()
                .map(|r| r.depth)
                .collect::<Vec<_>>(),
            [0, 1, 1, 0]
        )
    });
    let parent =
        h.v.debug_bounds("symbol-glyph-icons/symbol-class.svg")
            .unwrap();
    let child =
        h.v.debug_bounds("symbol-glyph-icons/symbol-method.svg")
            .unwrap();
    h.v.update(|_, app| {
        assert_eq!(
            f32::from(child.origin.x - parent.origin.x),
            app.global::<ThemeAdapter>().scales.metric.tree_indent
        )
    });
    h.close();
}
#[gpui::test]
fn the_symbol_containing_the_caret_is_selected_first(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.owner
        .update(&mut h.v, |v, cx| v.select_at(20, false, false, cx));
    h.open();
    h.settled();
    assert_eq!(
        h.owner
            .read_with(&h.v, |v, _| v.popup.as_ref().unwrap().state.selected),
        Some(1)
    );
    h.close();
}
#[gpui::test]
fn typing_filters_by_name_and_shows_ancestors_as_secondary_text(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.open();
    h.settled();
    let parent =
        h.v.debug_bounds("symbol-glyph-icons/symbol-class.svg")
            .unwrap()
            .origin
            .x;
    h.filtered("Useful");
    assert_eq!(
        h.v.debug_bounds("symbol-glyph-icons/symbol-method.svg")
            .unwrap()
            .origin
            .x,
        parent
    );
    assert_eq!(h.names(), ["doSomethingUseful"]);
    h.owner.read_with(&h.v, |v, _| {
        assert_eq!(
            v.popup.as_ref().unwrap().symbols.as_ref().unwrap().rows[1].secondary,
            "Outer"
        )
    });
    h.close();
}
#[gpui::test]
fn a_camel_hump_query_ranks_the_hump_match_first(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.open();
    h.settled();
    h.filtered("dsu");
    assert_eq!(h.names()[0], "doSomethingUseful");
    h.close();
}
#[gpui::test]
fn filtering_runs_off_the_ui_thread_and_only_the_latest_query_applies(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.open();
    h.settled();
    let (release, gate) = tokio::sync::oneshot::channel();
    crate::symbols::FILTER_GATE.with(|g| *g.borrow_mut() = Some(gate));
    h.v.simulate_input("d");
    h.until(|v| {
        v.popup
            .as_ref()
            .unwrap()
            .symbols
            .as_ref()
            .unwrap()
            .filter_running
    });
    h.v.simulate_input("s");
    h.v.simulate_input("u");
    assert_ne!(
        h.owner.read_with(&h.v, |v, _| v
            .popup
            .as_ref()
            .unwrap()
            .state
            .query()
            .to_owned()),
        "dsu"
    );
    release.send(()).unwrap();
    h.until(|v| v.popup.as_ref().unwrap().state.query() == "dsu");
    assert_eq!(h.names()[0], "doSomethingUseful");
    assert!(
        crate::symbols::FILTER_JOBS
            .lock()
            .unwrap()
            .iter()
            .all(|main| !*main)
    );
    h.close();
}
#[gpui::test]
fn enter_jumps_to_the_symbol_name_and_records_a_back_entry(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.open();
    h.settled();
    h.filtered("Useful");
    h.v.simulate_keystrokes("enter");
    h.owner.read_with(&h.v, |v, _| {
        assert!(v.popup.is_none());
        assert_eq!(
            v.documents.active().unwrap().selections.selections[0].head,
            20
        );
        assert!(v.action_context().can_go_back);
    });
    h.close();
}
#[gpui::test]
fn enter_notifies_the_platform_once_and_hides_tooltips(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.open();
    h.settled();
    crate::language::SELECTION_NOTIFICATIONS.with(|n| n.set(0));
    h.owner.update(&mut h.v, |v, cx| {
        v.tooltips = crate::tooltip::TooltipHost::new(0.);
        cx.notify();
    });
    h.v.run_until_parked();
    h.owner.update(&mut h.v, |v, cx| {
        v.hover_tooltip(Some("toolbar-settings"), cx);
        v.tooltips.tick();
        cx.notify();
    });
    h.v.run_until_parked();
    assert!(h.owner.read_with(&h.v, |v, _| v.tooltips.visible()));
    h.v.update(|window, app| {
        h.owner.update(app, |v, cx| {
            let popup = v.popup.as_ref().unwrap();
            let index = popup.state.filtered[popup.state.selected.unwrap()].index;
            v.accept_symbol(index, window, cx);
        })
    });
    h.v.run_until_parked();
    assert_eq!(
        crate::language::SELECTION_NOTIFICATIONS.with(|n| n.get()),
        1
    );
    h.owner.read_with(&h.v, |v, _| {
        assert!(
            !v.tooltips.visible() && !v.diagnostic_hover.shown() && v.signature.showing.is_none()
        )
    });
    h.close();
}
#[gpui::test]
fn escape_closes_and_keeps_the_selection(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    let before = h.owner.read_with(&h.v, |v, _| {
        v.documents.active().unwrap().selections.clone()
    });
    h.open();
    h.settled();
    h.v.simulate_keystrokes("escape");
    h.owner.read_with(&h.v, |v, _| {
        assert!(v.popup.is_none());
        assert_eq!(v.documents.active().unwrap().selections, before);
    });
    h.close();
}
#[gpui::test]
fn opening_runs_a_pending_syntax_command_first(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.owner.update(&mut h.v, |v, _| {
        v.documents
            .get_mut(v.documents.active.unwrap())
            .unwrap()
            .syntax
            .pending_command = Some(crate::state::syntax::PendingCommand {
            id: crate::state::syntax::SyntaxCommand::MoveToMatchingBracket,
            version: 0,
            deadline: Duration::from_secs(1000),
        })
    });
    h.open();
    h.owner.read_with(&h.v, |v, _| {
        assert!(
            v.documents
                .active()
                .unwrap()
                .syntax
                .pending_command
                .is_none()
        )
    });
    h.close();
}
#[gpui::test]
fn loading_row_shows_until_the_answer_arrives(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.mode("timeout");
    h.open();
    h.owner.read_with(&h.v, |v, _| {
        assert_eq!(
            v.popup.as_ref().unwrap().state.state(),
            crate::state::popup::ListState::Indexing
        );
        assert_eq!(
            v.popup.as_ref().unwrap().symbols.as_ref().unwrap().status,
            Status::Loading
        );
    });
    h.close();
}
#[gpui::test]
fn a_file_without_symbols_says_so(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.answer(json!([]));
    h.open();
    h.settled();
    assert!(h.names().is_empty());
    h.owner.read_with(&h.v, |v, _| {
        assert_eq!(
            v.popup.as_ref().unwrap().symbols.as_ref().unwrap().status,
            Status::Empty
        )
    });
    h.close();
}
#[gpui::test]
fn a_failed_structure_request_shows_unavailable(cx: &mut TestAppContext) {
    for mode in ["timeout", "error", "closed"] {
        let mut h = Harness::new(cx);
        h.mode(mode);
        h.open();
        h.until(|v| {
            v.popup
                .as_ref()
                .is_some_and(|p| p.symbols.as_ref().unwrap().status == Status::Unavailable)
        });
        assert!(h.names().is_empty());
        h.close();
    }
}
#[gpui::test]
fn the_structure_list_stops_at_the_limit(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.answer(Value::Array(
        (0..50001)
            .map(|i| symbol(&format!("v{i}"), 13, 0, 0, vec![]))
            .collect(),
    ));
    h.open();
    h.settled();
    h.owner.read_with(&h.v, |v, _| {
        let p = &v.popup.as_ref().unwrap().state;
        assert_eq!(p.items.len(), 50001);
        assert_eq!(p.items.last().unwrap().text, "First 50000 symbols");
        assert!(!p.items.last().unwrap().enabled);
    });
    h.close();
}
#[gpui::test]
fn typed_text_reaches_the_query_through_the_input_handler(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.open();
    h.settled();
    h.filtered("Useful");
    assert_eq!(h.query(), "Useful");
    h.close();
}
#[gpui::test]
fn backspace_reconstruction_yields_tiếng_in_the_structure_query(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.open();
    h.settled();
    h.v.simulate_keystrokes("t i e e n g backspace backspace backspace backspace");
    h.v.simulate_input("ếng");
    assert_eq!(h.query(), "tiếng");
    h.until(|v| v.popup.as_ref().unwrap().state.query() == "tiếng");
    assert_eq!(h.names(), ["tiếng"]);
    h.close();
}
#[gpui::test]
fn marked_text_filters_on_the_visible_query(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.open();
    h.settled();
    h.filtered("ti");
    assert_eq!(h.query(), "ti");
    h.v.update(|window, app| {
        h.owner.update(app, |v, cx| {
            v.replace_and_mark_text_in_range(None, "ếng", None, window, cx)
        })
    });
    h.until(|v| v.popup.as_ref().unwrap().state.query() == "tiếng");
    assert_eq!(h.names(), ["tiếng"]);
    h.close();
}
#[gpui::test]
fn enter_during_a_composition_only_commits(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.open();
    h.settled();
    h.v.simulate_input("ti");
    assert_eq!(h.query(), "ti");
    h.v.update(|window, app| {
        h.owner.update(app, |v, cx| {
            v.replace_and_mark_text_in_range(None, "ếng", None, window, cx)
        })
    });
    h.v.simulate_keystrokes("enter");
    h.owner.read_with(&h.v, |v, _| {
        assert!(v.popup.is_some());
        assert!(v.line_input.as_ref().unwrap().composition().is_none());
    });
    assert_eq!(h.query(), "tiếng");
    h.close();
}
#[gpui::test]
fn the_action_is_disabled_without_the_capability_in_a_large_file_and_without_a_server(
    cx: &mut TestAppContext,
) {
    let mut h = Harness::new(cx);
    let ready = h.owner.read_with(&h.v, |v, _| v.action_context());
    for c in [
        crate::state::actions::ActionContext {
            can_document_symbols: false,
            ..ready
        },
        crate::state::actions::ActionContext {
            large_file: true,
            ..ready
        },
        crate::state::actions::ActionContext {
            server_ready: false,
            ..ready
        },
    ] {
        assert!(
            !crate::state::actions::ActionId::FileStructure
                .spec()
                .enabled(&c, true)
        );
    }
    h.close();
}
#[gpui::test]
fn file_structure_works_in_a_read_only_document(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.owner.update(&mut h.v, |v, _| {
        v.documents
            .get_mut(v.documents.active.unwrap())
            .unwrap()
            .read_only_reason = Some("dependency".into())
    });
    h.open();
    h.settled();
    assert_eq!(h.names().len(), 4);
    h.close();
}
#[gpui::test]
fn a_flat_server_answer_lists_without_indentation(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.answer(json!([{"name":"flat","kind":13,"location":{"uri":tempest_lsp::sync::path_to_uri(&h.fixture.root.join("a.ts")).unwrap(),"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":1}}}}]));
    h.open();
    h.settled();
    h.owner.read_with(&h.v, |v, _| {
        assert_eq!(
            v.popup.as_ref().unwrap().symbols.as_ref().unwrap().rows[0].depth,
            0
        )
    });
    h.close();
}
#[test]
fn shift_cmd_o_is_bound_to_file_structure() {
    assert_eq!(
        crate::state::actions::ActionId::FileStructure
            .spec()
            .shortcut
            .unwrap()
            .keystroke(),
        "shift-cmd-o"
    );
}

#[gpui::test]
fn an_answer_for_an_older_version_is_requested_again_and_enter_waits(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.mode("timeout");
    h.open();
    h.v.run_until_parked();
    let before = h.owner.read_with(&h.v, |v, _| {
        v.documents.active().unwrap().selections.clone()
    });
    h.owner.update(&mut h.v, |v, cx| {
        let doc = v.documents.get_mut(v.documents.active.unwrap()).unwrap();
        let transaction = tempest_text::Transaction::new(
            vec![tempest_text::Change::new(0..0, " ")],
            doc.selections.clone(),
            doc.selections.clone(),
        );
        doc.apply(
            &transaction,
            tempest_text::EditKind::Isolated,
            Duration::ZERO,
        )
        .unwrap();
        cx.notify();
    });
    h.v.simulate_keystrokes("enter");
    h.owner.read_with(&h.v, |v, _| {
        assert!(v.popup.is_some());
        assert!(!v.action_context().can_go_back);
    });
    h.mode("normal");
    h.settled();
    assert!(
        h.fixture
            .messages()
            .iter()
            .filter(|m| m["method"] == "textDocument/documentSymbol")
            .count()
            >= 2
    );
    h.owner.read_with(&h.v, |v, _| {
        let s = v.popup.as_ref().unwrap().symbols.as_ref().unwrap();
        assert_eq!(
            s.ticket.as_ref().unwrap().version,
            v.documents.active().unwrap().version
        );
        assert_eq!(
            before.selections.len(),
            v.documents.active().unwrap().selections.selections.len()
        );
    });
    h.close();
}

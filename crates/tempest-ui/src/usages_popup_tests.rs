use crate::{
    foundation::Foundation,
    state::{
        find_usages::{PopupRow, PopupStatus, Scope},
        lsp::{
            Event,
            tests::{ReferencePeer, runtime},
        },
    },
    usages_popup::Session,
};
use gpui::{Context, Entity, EntityInputHandler, TestAppContext, VisualTestContext, Window};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tempest_lsp::lifecycle::{ServerId, State};
use tempest_text::Buffer;

const OPEN: &str = "cmd-alt-f7";
const SOURCE: &str = "let count = 0;\ncount++;\n";

struct Workbench {
    temp: tempfile::TempDir,
    owner: Entity<Foundation>,
    visual: VisualTestContext,
    peer: ReferencePeer,
}

impl Workbench {
    fn open(cx: &mut TestAppContext, source: &str) -> Self {
        cx.executor().allow_parking();
        let (temp, owner, visual) = crate::input::tests::setup(cx, source.as_bytes());
        let (peer, session) = ReferencePeer::start(Buffer::new(source));
        let root = temp.path().canonicalize().unwrap();
        let mut work = Self {
            temp,
            owner,
            visual,
            peer,
        };
        work.until(|w| w.read(|v| v.documents.active().is_some()));
        work.update(|view, window, cx| {
            view.canonical_file_operation_root = Some(root);
            view.lsp_session = Some(session);
            let doc = view.documents.active().unwrap();
            view.lsp_attached.insert(doc.id, doc.key().unwrap().clone());
            view.select_at(4, false, false, cx);
            window.activate_window();
        });
        work.ready();
        work
    }

    fn ready(&mut self) {
        self.set_ready();
        self.sync_origin();
    }

    fn sync_origin(&mut self) {
        self.update(|view, _, cx| {
            let doc = view.documents.active().unwrap();
            view.receive_language_event(
                view.lsp_epoch,
                Event::Synced {
                    server: ServerId(1),
                    key: doc.key().unwrap().clone(),
                    local: doc.version,
                    protocol: 1,
                },
                cx,
            );
        });
        self.visual.run_until_parked();
    }

    fn set_ready(&mut self) {
        let connection = self.peer.connection.clone();
        self.update(|view, _, cx| {
            view.receive_language_event(
                view.lsp_epoch,
                Event::State {
                    server: ServerId(1),
                    state: State::Ready {
                        encoding: connection.encoding,
                        generation: connection.generation,
                    },
                    connection: Some(connection),
                },
                cx,
            );
        });
        self.visual.run_until_parked();
    }

    fn server_state(&mut self, state: State) {
        self.update(|view, _, cx| {
            view.receive_language_event(
                view.lsp_epoch,
                Event::State {
                    server: ServerId(1),
                    state,
                    connection: None,
                },
                cx,
            );
            view.lsp_versions.clear();
        });
        self.visual.run_until_parked();
    }

    fn wait_for_find_results(&mut self) {
        use crate::state::find_results::Status;
        self.until(|w| {
            w.read(|v| {
                v.find_window
                    .window
                    .active()
                    .is_some_and(|tab| matches!(tab.run.status, Status::Done(_)))
            })
        });
    }

    fn assert_no_reference_request(&self) {
        assert!(
            self.peer
                .messages
                .try_iter()
                .all(|message| message["method"] != "textDocument/references"),
            "reference request sent unexpectedly",
        );
    }

    fn update<R>(
        &mut self,
        f: impl FnOnce(&mut Foundation, &mut Window, &mut Context<Foundation>) -> R,
    ) -> R {
        self.visual
            .update(|window, cx| self.owner.update(cx, |view, cx| f(view, window, cx)))
    }

    fn read<R>(&self, f: impl FnOnce(&Foundation) -> R) -> R {
        self.owner.read_with(&self.visual, |view, _| f(view))
    }

    fn popup<R>(&self, f: impl FnOnce(&Session) -> R) -> R {
        self.read(|view| f(view.popup.as_ref().unwrap().usages.as_ref().unwrap()))
    }

    #[track_caller]
    fn until(&mut self, mut ready: impl FnMut(&mut Self) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            self.visual
                .executor()
                .advance_clock(Duration::from_millis(32));
            self.visual.run_until_parked();
            if ready(self) {
                return;
            }
            assert!(Instant::now() < deadline, "usages popup did not settle");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn keys(&mut self, keys: &str) {
        self.visual.simulate_keystrokes(keys);
        self.visual.run_until_parked();
    }

    fn message(&mut self, method: &str) -> Value {
        let mut found = None;
        self.until(|work| {
            found = work
                .peer
                .messages
                .try_iter()
                .find(|message| message["method"] == method);
            found.is_some()
        });
        found.unwrap()
    }

    fn answer(&mut self, locations: Value) {
        let request = self.message("textDocument/references");
        assert_eq!(request["params"]["context"]["includeDeclaration"], false);
        self.peer
            .replies
            .send(json!({"jsonrpc":"2.0","id":request["id"],"result":locations}))
            .unwrap();
        self.until(|w| w.popup(|p| p.model.status.message() != Some("Finding usages…")));
    }

    fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.temp.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path
    }

    fn origin(&self) -> PathBuf {
        self.temp.path().join("a.ts")
    }

    fn hits(&self, path: &Path, count: usize) -> Value {
        json!(
            (0..count)
                .map(|line| location(path, line, 0))
                .collect::<Vec<_>>()
        )
    }
}

impl Drop for Workbench {
    fn drop(&mut self) {
        if let Some(session) = self.update(|v, _, _| v.take_language_server_for_shutdown()) {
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
fn cmd_alt_f7_opens_the_popup_at_the_caret_with_file_and_line(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, SOURCE);
    work.keys(OPEN);
    work.answer(json!([location(&work.origin(), 1, 0)]));
    let panel = work.visual.debug_bounds("usages-popup").unwrap();
    let anchor = work.update(|view, window, cx| view.caret_anchor_rect(4, window, cx).unwrap().0);
    assert!(f32::from(panel.origin.y) >= anchor.y + anchor.height);
    assert!(work.visual.debug_bounds("usages-popup-row-0").is_some());
    work.popup(|p| {
        let file = &p.model.files[0];
        assert_eq!(file.label.as_ref(), "a.ts");
        assert_eq!(file.usages[0].line + 1, 2);
        assert_eq!(file.usages[0].kind, Some(tempest_syntax::UsageKind::Write));
        let usage = &file.usages[0];
        assert_eq!(usage.preview.as_ref(), "count++;");
        assert_eq!(&usage.preview[usage.preview_match.clone()], "count");
    });
}

#[gpui::test]
fn unsupported_reference_uris_do_not_consume_the_usage_limit(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, SOURCE);
    let supported = location(&work.origin(), 1, 0);
    let mut locations = (0..=crate::state::lsp::USAGE_LIMIT)
        .map(|line| {
            json!({"uri":"untitled:usage.ts", "range":{
                "start":{"line":line,"character":0}, "end":{"line":line,"character":5}
            }})
        })
        .collect::<Vec<_>>();
    locations.push(supported);
    work.keys(OPEN);
    work.answer(json!(locations));
    work.popup(|popup| {
        assert!(matches!(popup.rows.as_slice(), [PopupRow::Usage { .. }]));
        assert_eq!(popup.model.files[0].usages[0].line, 1);
        assert!(!popup.model.capped);
    });
}

#[gpui::test]
fn arrows_and_page_keys_move_the_selection_and_enter_jumps(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, SOURCE);
    let other = work.write("b.ts", &"count;\n".repeat(30));
    work.keys(OPEN);
    work.answer(work.hits(&other, 30));
    let selected = |w: &Workbench| w.read(|v| v.popup.as_ref().unwrap().state.selected.unwrap());
    assert_eq!(selected(&work), 0);
    work.keys("down");
    assert_eq!(selected(&work), 1);
    work.keys("pagedown");
    assert!(selected(&work) > 1);
    work.keys("pageup up");
    assert_eq!(selected(&work), 0);
    work.keys("down enter");
    work.until(|w| w.read(|v| v.documents.active().unwrap().path.ends_with("b.ts")));
    work.read(|view| {
        assert!(view.popup.is_none());
        assert!(view.editor_focused());
        let selection = view.documents.active().unwrap().selections.selections[0];
        assert_eq!((selection.anchor, selection.head), (7, 12));
    });
}

#[gpui::test]
fn enter_on_a_usage_in_the_active_file_jumps_there(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, SOURCE);
    work.keys(OPEN);
    work.answer(json!([location(&work.origin(), 1, 0)]));
    work.keys("enter");
    work.read(|view| {
        assert!(view.popup.is_none());
        let selection = view.documents.active().unwrap().selections.selections[0];
        assert_eq!((selection.anchor, selection.head), (15, 20));
    });
}

#[gpui::test]
fn the_first_hundred_usages_show_then_enter_adds_the_next_hundred(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, SOURCE);
    let other = work.write("b.ts", &"count;\n".repeat(250));
    work.keys(OPEN);
    work.answer(work.hits(&other, 250));
    work.popup(|p| {
        assert_eq!(p.rows.len(), 101);
        assert!(matches!(p.rows[100], PopupRow::More(150)));
    });
    work.keys("up enter");
    work.popup(|p| {
        assert_eq!(p.rows.len(), 201);
        assert!(matches!(
            p.rows[100],
            PopupRow::Usage {
                occurrence: 100,
                ..
            }
        ));
        assert!(matches!(p.rows[200], PopupRow::More(50)));
    });
    assert_eq!(
        work.read(|v| v.popup.as_ref().unwrap().state.selected),
        Some(100)
    );
}

#[gpui::test]
fn no_usages_shows_the_message_and_escape_restores_editor_focus(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, SOURCE);
    work.keys(OPEN);
    work.answer(json!([]));
    work.popup(|p| assert_eq!(p.model.status.message(), Some("No usages found")));
    work.keys("escape");
    assert!(work.read(|v| v.popup.is_none() && v.editor_focused()));
}

#[gpui::test]
fn closing_the_popup_while_waiting_sends_cancel_request(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, SOURCE);
    work.keys(OPEN);
    let request = work.message("textDocument/references");
    work.keys("escape");
    let cancel = work.message("$/cancelRequest");
    assert_eq!(cancel["params"]["id"], request["id"]);
    assert!(work.read(|v| v.popup.is_none()));
}

#[gpui::test]
fn the_popup_flips_above_the_caret_when_there_is_no_room_below(cx: &mut TestAppContext) {
    let source = format!("{SOURCE}{}", "count;\n".repeat(60));
    let mut work = Workbench::open(cx, &source);
    let path = work.origin();
    work.update(|view, _, cx| {
        view.select_at(source.len() - 7, false, false, cx);
    });
    work.visual.run_until_parked();
    work.keys(OPEN);
    work.answer(json!(
        (2..25)
            .map(|line| location(&path, line, 0))
            .collect::<Vec<_>>()
    ));
    let panel = work.visual.debug_bounds("usages-popup").unwrap();
    let anchor = work.update(|view, window, cx| {
        view.caret_anchor_rect(source.len() - 7, window, cx)
            .unwrap()
            .0
    });
    assert!(f32::from(panel.bottom()) <= anchor.y);
}

#[gpui::test]
fn cmd_alt_f7_while_composing_commits_the_mark_first(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, SOURCE);
    work.update(|view, window, cx| {
        view.replace_and_mark_text_in_range(Some(4..9), "tiếng", None, window, cx);
        assert!(view.composition().is_some());
    });
    work.keys(OPEN);
    work.sync_origin();
    work.answer(json!([]));
    assert!(work.read(|view| view.composition().is_none() && view.line_input.is_none()));
    work.popup(|p| assert_eq!(p.model.query.symbol, "tiếng"));
}

#[gpui::test]
fn the_popup_shows_analysing_until_the_server_is_ready_and_the_origin_is_synced(
    cx: &mut TestAppContext,
) {
    use crate::state::actions::ActionId;
    let mut work = Workbench::open(cx, SOURCE);
    work.server_state(State::Starting);
    work.read(|view| {
        let context = view.action_context();
        assert!(ActionId::ShowUsages.spec().enabled(&context, true));
        assert!(!ActionId::FindUsages.spec().enabled(&context, true));
    });
    work.keys(OPEN);
    assert!(work.visual.debug_bounds("Analysing…").is_some());
    work.assert_no_reference_request();
    work.set_ready();
    assert!(work.visual.debug_bounds("Analysing…").is_some());
    work.assert_no_reference_request();
    work.sync_origin();
    work.answer(json!([location(&work.origin(), 1, 0)]));
    work.popup(|p| assert!(matches!(p.model.status, PopupStatus::Ready)));
}

#[gpui::test]
fn startup_failure_leaves_an_error_in_the_popup(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, SOURCE);
    work.server_state(State::Starting);
    work.keys(OPEN);
    work.server_state(State::Stopped("The test server stopped".into()));
    assert!(
        work.visual
            .debug_bounds("The test server stopped")
            .is_some()
    );
    work.assert_no_reference_request();
}

#[gpui::test]
fn a_starting_server_that_lacks_references_when_ready_shows_unsupported(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, SOURCE);
    work.server_state(State::Starting);
    work.keys(OPEN);
    work.peer.connection.capabilities = Default::default();
    work.ready();
    work.popup(|p| assert!(matches!(p.model.status, PopupStatus::Unsupported)));
    assert!(
        work.visual
            .debug_bounds(crate::find_usages::UNSUPPORTED)
            .is_some()
    );
    work.assert_no_reference_request();
}

#[gpui::test]
fn work_done_progress_shows_analysing_then_an_incomplete_answer(cx: &mut TestAppContext) {
    use tempest_lsp::progress::{Progress, Token};
    let mut work = Workbench::open(cx, SOURCE);
    work.keys(OPEN);
    work.update(|view, _, cx| {
        view.receive_language_event(
            view.lsp_epoch,
            Event::Progress(Progress {
                server: ServerId(1),
                token: Token::Number(1),
                title: "Analysing project".into(),
                message: None,
                percentage: None,
                done: false,
            }),
            cx,
        );
    });
    work.visual.run_until_parked();
    assert!(work.visual.debug_bounds("Analysing…").is_some());
    work.answer(json!([location(&work.origin(), 1, 0)]));
    assert!(work.popup(|p| p.model.incomplete));
    assert!(
        work.visual
            .debug_bounds("Server still analysing. Results may be incomplete.")
            .is_some()
    );
}

#[gpui::test]
fn cmd_alt_f7_again_switches_scope_and_the_more_count_without_requesting_again(
    cx: &mut TestAppContext,
) {
    let mut work = Workbench::open(cx, SOURCE);
    let source = "count;\n".repeat(110);
    let project = work.write("b.ts", &source);
    let dependency = work.write("node_modules/library/index.ts", &source);
    work.keys(OPEN);
    let mut targets = work.hits(&project, 110).as_array().unwrap().clone();
    targets.extend(
        work.hits(&dependency, 110)
            .as_array()
            .unwrap()
            .iter()
            .cloned(),
    );
    work.answer(json!(targets));
    work.popup(|p| {
        assert_eq!(p.model.query.scope, Scope::PROJECT_FILES);
        assert!(matches!(p.rows[100], PopupRow::More(10)));
    });
    work.keys(OPEN);
    work.popup(|p| {
        assert_eq!(p.model.query.scope, Scope::AllPlaces);
        assert!(matches!(p.rows[100], PopupRow::More(120)));
    });
    work.keys("up enter");
    work.popup(|p| assert!(matches!(p.rows[200], PopupRow::More(20))));
    work.keys(OPEN);
    work.popup(|p| {
        assert_eq!(p.model.query.scope, Scope::PROJECT_FILES);
        assert!(matches!(p.rows[100], PopupRow::More(10)));
    });
    work.assert_no_reference_request();
}

#[gpui::test]
fn cmd_alt_f7_toggles_all_places_with_the_last_named_scope(cx: &mut TestAppContext) {
    use crate::{
        find_usages::ClassifiedUsages,
        state::{
            find_results::Source,
            find_usages::{UsageQuery, classify},
        },
    };
    use std::sync::atomic::AtomicBool;
    use tempest_lsp::{
        lifecycle::Encoding,
        sync::{Position, Range},
    };
    use tempest_project::DocumentKey;
    use tempest_scopes::{CONFIG_PATH, ScopeFile, ScopeRef};

    let mut work = Workbench::open(cx, SOURCE);
    let config = work.write(
        CONFIG_PATH,
        r#"{"scopes":[{"name":"Source","pattern":"a.ts"}]}"#,
    );
    assert!(config.is_file());
    let origin = DocumentKey::new(work.origin()).unwrap();
    let other = DocumentKey::new(work.write("b.ts", "count;")).unwrap();
    let root = work.temp.path().canonicalize().unwrap();
    let files = classify(
        [(origin.clone(), 1), (other, 0)]
            .map(|(key, line)| crate::state::lsp::UsageTarget {
                key,
                range: Range {
                    start: Position { line, character: 0 },
                    end: Position { line, character: 5 },
                },
                encoding: Encoding::Utf16,
            })
            .into(),
        "count",
        &Default::default(),
        &root,
        &AtomicBool::new(false),
    );
    let file = ScopeFile::load(&root);
    let named = Scope::Named(ScopeRef::User("Source".into()));
    work.update(|view, window, cx| {
        view.install_scopes(file, &[], cx);
        view.begin_usages_popup(
            UsageQuery {
                origin,
                symbol: "count".into(),
                byte: 4,
                scope: named.clone(),
            },
            None,
            window,
            cx,
        );
        view.finish_usages_popup(
            Ok(ClassifiedUsages {
                files: files.into(),
                capped: false,
                timing: None,
            }),
            cx,
        );
    });
    work.visual.run_until_parked();
    assert!(work.visual.debug_bounds("usages-scope-Source").is_some());
    work.popup(|p| assert_eq!(p.rows.len(), 1));
    work.keys(OPEN);
    assert!(
        work.visual
            .debug_bounds("usages-scope-All places")
            .is_some()
    );
    work.popup(|p| {
        assert_eq!(p.model.query.scope, Scope::AllPlaces);
        assert_eq!(p.rows.len(), 2);
    });
    work.keys(OPEN);
    work.popup(|p| {
        assert_eq!(p.model.query.scope, named);
        assert_eq!(p.rows.len(), 1);
    });
    work.keys("alt-f7");
    work.wait_for_find_results();
    work.read(|view| {
        let tab = view.find_window.window.active().unwrap();
        assert!(matches!(&tab.source, Source::Usages(query) if query.scope == named));
        assert_eq!(tab.tree.counts(), (1, 1));
    });
    work.assert_no_reference_request();

    work.update(|view, window, cx| view.focus_editor(window, cx));
    work.keys(OPEN);
    work.answer(json!([location(&work.origin(), 1, 0)]));
    work.popup(|p| assert_eq!(p.model.query.scope, Scope::PROJECT_FILES));
    assert!(
        work.visual
            .debug_bounds("usages-scope-Project Files")
            .is_some()
    );
    work.keys(OPEN);
    work.keys(OPEN);
    work.popup(|p| assert_eq!(p.model.query.scope, Scope::PROJECT_FILES));
    work.assert_no_reference_request();
}

#[gpui::test]
fn alt_f7_in_the_popup_opens_all_rows_in_the_current_scope_without_a_request(
    cx: &mut TestAppContext,
) {
    use crate::{find_window::Focus, state::find_results::Source};
    let mut work = Workbench::open(cx, SOURCE);
    let source = "count;\n".repeat(110);
    let project = work.write("b.ts", &source);
    let dependency = work.write("node_modules/library/index.ts", &source);
    work.keys(OPEN);
    let mut targets = work.hits(&project, 110).as_array().unwrap().clone();
    targets.push(location(&dependency, 0, 0));
    work.answer(json!(targets));
    work.popup(|p| assert!(matches!(p.rows[100], PopupRow::More(10))));
    work.keys(OPEN);
    work.keys("alt-f7");
    work.wait_for_find_results();
    work.read(|v| {
        let tab = v.find_window.window.active().unwrap();
        assert!(matches!(&tab.source, Source::Usages(q) if q.scope == Scope::AllPlaces));
        assert_eq!(tab.tree.counts(), (2, 111));
        assert!(v.popup.is_none());
        assert!(v.find_window_focused());
        assert_eq!(v.find_window.focus, Focus::Tree);
    });
    work.assert_no_reference_request();
}

#[gpui::test]
fn the_open_in_find_button_obeys_pin_and_reuse_rules(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, SOURCE);
    let origin = work.origin();
    let mut ids = Vec::new();
    for _ in 0..3 {
        work.update(|view, window, cx| view.focus_editor(window, cx));
        work.visual.run_until_parked();
        work.keys(OPEN);
        work.answer(json!([location(&origin, 1, 0)]));
        let at = work
            .visual
            .debug_bounds("usages-open-find")
            .unwrap()
            .center();
        work.visual.simulate_click(at, gpui::Modifiers::default());
        work.wait_for_find_results();
        ids.push(work.read(|v| v.find_window.window.active().unwrap().id));
        if ids.len() == 1 {
            work.update(|view, window, cx| view.toggle_find_pin(ids[0], window, cx));
        }
    }
    work.read(|view| {
        let tabs = &view.find_window.window.sessions;
        assert_eq!(tabs.len(), 2);
        assert!(tabs[0].pinned);
        assert_eq!(tabs[0].id, ids[0]);
        assert_eq!(tabs[1].id, ids[2]);
        assert_ne!(ids[1], ids[2]);
    });
    work.assert_no_reference_request();
}

#[gpui::test]
fn modifier_taps_and_editor_actions_leave_the_popup_open(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, SOURCE);
    work.keys(OPEN);
    work.answer(json!([location(&work.origin(), 1, 0)]));
    for _ in 0..2 {
        work.visual.simulate_modifiers_change(gpui::Modifiers {
            shift: true,
            ..Default::default()
        });
        work.visual
            .simulate_modifiers_change(gpui::Modifiers::default());
    }
    work.keys("cmd-w x");
    assert_eq!(
        work.read(|view| {
            let doc = view.documents.active().unwrap();
            doc.buffer.as_ref().unwrap().serialize()
        }),
        SOURCE
    );
    work.popup(|p| assert_eq!(p.model.query.scope, Scope::PROJECT_FILES));
    work.assert_no_reference_request();
}

#[gpui::test]
fn escape_closes_the_usages_popup_before_ending_an_active_snippet(cx: &mut TestAppContext) {
    use crate::state::snippet::SnippetSession;
    let mut work = Workbench::open(cx, SOURCE);
    work.update(|view, _, cx| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        doc.snippet = SnippetSession::start(vec![vec![4..9], vec![10..10]], &doc.selections);
        assert!(doc.snippet.is_some());
        cx.notify();
    });
    work.keys(OPEN);
    work.answer(json!([location(&work.origin(), 1, 0)]));
    work.keys("escape");
    work.read(|view| {
        assert!(view.popup.is_none());
        assert!(view.editor_focused());
        assert!(view.documents.active().unwrap().snippet.is_some());
    });
}

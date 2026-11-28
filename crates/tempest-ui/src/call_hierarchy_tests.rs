use crate::{
    actions,
    call_hierarchy::ROWS_RENDERED,
    foundation::Foundation,
    state::{
        actions::ActionId,
        call_hierarchy::Mode,
        dock::{Side, ToolWindowId},
        lsp::tests::{Fixture, process_group_alive, runtime},
        menus::{MENUS, Row},
        theme::Appearance,
    },
    theme_adapter::ThemeAdapter,
};
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext, WindowHandle};
use gpui_component::Root;
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant},
};
use tempest_text::Selection;

const PREPARE: &str = "textDocument/prepareCallHierarchy";
const INCOMING: &str = "callHierarchy/incomingCalls";
const OUTGOING: &str = "callHierarchy/outgoingCalls";
const WINDOW: ToolWindowId = ToolWindowId::CallHierarchy;
const HINT: &str = "Press ⌃⌥H on a symbol to see its callers";

struct Harness {
    fixture: Fixture,
    owner: Entity<Foundation>,
    window: WindowHandle<Root>,
    visual: VisualTestContext,
}

impl Harness {
    fn new(
        cx: &mut TestAppContext,
        provider: bool,
        running: bool,
        symlink: bool,
        timeout: Duration,
    ) -> Self {
        cx.executor().allow_parking();
        let mut fixture = Fixture::new(false);
        fixture.environment.log = None;
        fixture.environment.request_timeout = timeout;
        let root = if symlink {
            let alias = fixture.temp.path().join("linked");
            std::os::unix::fs::symlink(&fixture.root, &alias).unwrap();
            alias
        } else {
            fixture.root.canonicalize().unwrap()
        };
        fs::create_dir(root.join("src")).unwrap();
        let path = root.join("src/a.ts");
        fs::write(&path, "function first() {}\nfunction second() {}\n\n").unwrap();
        let caller_path = root.join("src/caller.ts");
        fs::write(&caller_path, "function caller() {}\n").unwrap();
        let script = fs::read_to_string(&fixture.server).unwrap()
            .replace("capabilities={}", if provider { "capabilities={'callHierarchyProvider':True}" } else { "capabilities={}" })
            .replace("while True:\n    length", "held = None\nwhile True:\n    length")
            .replace("    if method == 'shutdown':", r#"    if method in ('textDocument/prepareCallHierarchy', 'callHierarchy/incomingCalls', 'callHierarchy/outgoingCalls'):
        with open(log + '.config') as src: config = json.load(src)
        params = message['params']
        ident = message['id']
        if method == 'textDocument/prepareCallHierarchy':
            if config.get('prepare') == 'error':
                send(dict(id=ident, error=dict(code=-32603, message='prepare failed remotely')))
            elif config.get('prepare') != 'timeout':
                line = params['position']['line']
                result = config['roots'][line:line + 1]
                if config.get('prepare') == 'null': result = None
                if config.get('prepare') == 'empty': result = []
                send(dict(id=ident, result=result))
        elif method == 'callHierarchy/outgoingCalls':
            send(dict(id=ident, result=config['outgoing']))
        else:
            name = params['item']['name']
            result = config['incoming'] if name == 'first' else config['second'] if name == 'second' else []
            mode = config.get('calls')
            if mode == 'error' and name == 'caller':
                send(dict(id=ident, error=dict(code=-32603, message='child failed remotely')))
            elif mode == 'hold-first' and name == 'first':
                held = dict(id=ident, result=result)
            elif mode != 'timeout':
                send(dict(id=ident, result=result))
                if held is not None and name == 'new caller':
                    send(held)
                    held = None
    if method == 'shutdown':"#);
        fs::write(&fixture.server, script).unwrap();
        let dir = fixture.temp.path().join("support");
        if running {
            tempest_project::TrustStore::load(&dir)
                .trust(&root.canonicalize().unwrap())
                .unwrap();
        }
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
            crate::theme_adapter::register_fonts(app);
            app.bind_keys(actions::key_bindings(app));
            crate::project_switch::install(dir.clone(), &root, |_| {}, app);
        });
        let window = cx.add_window(|window, cx| {
            let owner = cx.new(|cx| {
                let mut view = Foundation::new(window, cx);
                view.lsp_environment = fixture.environment.clone();
                view.open_project(root, cx);
                if running {
                    view.begin_folder_trust(dir, cx);
                }
                view.open_document(path.clone(), cx);
                view.focus_editor(window, cx);
                view
            });
            Root::new(owner, window, cx)
        });
        let owner = window.root(cx).unwrap().read_with(cx, |root, _| {
            root.view().clone().downcast::<Foundation>().unwrap()
        });
        let mut h = Self {
            fixture,
            owner,
            window,
            visual: VisualTestContext::from_window(window.into(), cx),
        };
        h.config(json!({
            "roots": [item("first", &path, 0), item("second", &path, 1)],
            "incoming": [{"from":item("caller", &caller_path, 0), "fromRanges":[span(0)]}],
            "second": [{"from":item("new caller", &caller_path, 0), "fromRanges":[span(0)]}],
            "outgoing": [{"to":item("callee", &caller_path, 0), "fromRanges":[span(0)]}],
        }));
        h.until(|v| {
            v.editor_focused() && v.documents.active().is_some_and(|doc| doc.buffer.is_some())
        });
        if running {
            h.until(|v| v.language_server_ready() && !v.lsp_versions.is_empty());
        }
        h
    }

    fn configure(&self, key: &str, value: Value) {
        let path = self.fixture.log.with_extension("jsonl.config");
        let mut config: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        config[key] = value;
        self.config(config);
    }

    fn config(&self, config: Value) {
        fs::write(
            self.fixture.log.with_extension("jsonl.config"),
            serde_json::to_vec(&config).unwrap(),
        )
        .unwrap();
    }

    fn until(&mut self, ready: impl Fn(&Foundation) -> bool) {
        wait(&self.visual, || {
            self.owner.read_with(&self.visual, |view, _| ready(view))
        });
    }

    fn open(&mut self) {
        self.visual.simulate_keystrokes("ctrl-alt-h");
    }

    fn settled(&mut self) {
        self.until(|v| v.call_hierarchy.session.is_some() && v.call_hierarchy.pending.is_empty());
    }

    fn click(&mut self, selector: &'static str) {
        let center = self.visual.debug_bounds(selector).expect(selector).center();
        self.visual.simulate_mouse_down(
            center,
            gpui::MouseButton::Left,
            gpui::Modifiers::default(),
        );
        self.visual
            .simulate_mouse_up(center, gpui::MouseButton::Left, gpui::Modifiers::default());
        self.visual.run_until_parked();
    }

    fn requests(&self, method: &str) -> Vec<Value> {
        self.fixture
            .messages()
            .into_iter()
            .filter(|m| m["method"] == method)
            .collect()
    }

    fn names(&self) -> Vec<String> {
        self.owner.read_with(&self.visual, |v, _| {
            let tree = v.call_hierarchy.session.as_ref().unwrap().tree();
            tree.rows()
                .iter()
                .filter_map(|row| tree.get(&row.key)?.item.as_ref().map(|i| i.name.clone()))
                .collect()
        })
    }

    fn message(&mut self, expected: &str) {
        self.until(|v| {
            v.call_hierarchy.pending.is_empty() && v.call_hierarchy.message_text() == expected
        });
        assert!(self.visual.debug_bounds("call-hierarchy-message").is_some());
    }

    fn close(&mut self) {
        if let Some(session) = self.owner.update(&mut self.visual, |v, _| {
            v.take_language_server_for_shutdown()
        }) {
            runtime().block_on(session.shutdown());
        }
    }
}

fn wait(v: &VisualTestContext, ready: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        v.run_until_parked();
        if ready() {
            return;
        }
        assert!(Instant::now() < deadline, "call hierarchy did not settle");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn span(line: usize) -> Value {
    json!({"start":{"line":line,"character":9},"end":{"line":line,"character":14}})
}

fn item(name: &str, path: &std::path::Path, line: usize) -> Value {
    let uri = tempest_lsp::sync::path_to_uri(path.canonicalize().unwrap()).unwrap();
    json!({"name":name,"kind":12,"uri":uri,"range":span(line),"selectionRange":span(line),"data":{"symbol":name}})
}

fn running(cx: &mut TestAppContext) -> Harness {
    Harness::new(cx, true, true, false, Duration::from_secs(5))
}

#[gpui::test]
fn shortcut_prepares_at_the_caret_and_opens_focused_callers(cx: &mut TestAppContext) {
    let mut h = running(cx);
    h.visual.simulate_keystrokes("right right");
    h.open();
    h.settled();
    assert_eq!(
        h.requests(PREPARE)[0]["params"]["position"],
        json!({"line":0,"character":2})
    );
    assert_eq!(h.requests(INCOMING).len(), 1);
    assert_eq!(
        h.requests(INCOMING)[0]["params"]["item"]["data"],
        json!({"symbol":"first"})
    );
    assert_eq!(h.names(), ["first", "caller"]);
    h.owner.read_with(&h.visual, |v, _| {
        assert_eq!(v.dock.active_on(Side::Bottom), Some(WINDOW));
        assert!(v.tool_window_focused(WINDOW));
    });
    assert!(h.visual.debug_bounds("dock-tab-call-hierarchy").is_some());
    h.close();
}

#[gpui::test]
fn expanding_a_caller_sends_its_raw_item_only_once(cx: &mut TestAppContext) {
    let mut h = running(cx);
    h.open();
    h.settled();
    h.click("call-hierarchy-disclosure-1");
    h.settled();
    assert_eq!(h.requests(INCOMING).len(), 2);
    assert_eq!(
        h.requests(INCOMING)[1]["params"]["item"],
        item("caller", &h.fixture.root.join("src/caller.ts"), 0)
    );
    h.click("call-hierarchy-disclosure-1");
    h.click("call-hierarchy-disclosure-1");
    h.settled();
    assert_eq!(h.requests(INCOMING).len(), 2);
    h.close();
}

#[gpui::test]
fn header_switches_directions_and_retains_each_tree(cx: &mut TestAppContext) {
    let mut h = running(cx);
    h.open();
    h.settled();
    h.click("call-hierarchy-disclosure-1");
    h.settled();
    h.click("call-hierarchy-callees");
    h.settled();
    assert_eq!(h.names(), ["first", "callee"]);
    assert_eq!(h.requests(OUTGOING)[0]["params"]["item"]["name"], "first");
    h.click("call-hierarchy-callers");
    h.settled();
    assert_eq!(h.names(), ["first", "caller"]);
    h.owner.read_with(&h.visual, |v, _| {
        let session = v.call_hierarchy.session.as_ref().unwrap();
        assert_eq!(session.mode, Mode::Callers);
        assert!(session.tree().rows()[1].expanded);
    });
    h.click("call-hierarchy-callees");
    h.settled();
    assert_eq!(h.requests(INCOMING).len(), 2);
    assert_eq!(h.requests(OUTGOING).len(), 1);
    h.close();
}

#[gpui::test]
fn a_late_reply_cannot_change_a_replacement_session(cx: &mut TestAppContext) {
    let mut h = running(cx);
    h.configure("calls", json!("hold-first"));
    h.open();
    wait(&h.visual, || h.requests(INCOMING).len() == 1);
    h.window
        .update(&mut h.visual, |_, window, cx| {
            h.owner.update(cx, |v, cx| {
                let id = v.documents.active.unwrap();
                v.documents.get_mut(id).unwrap().selections.selections[0] = Selection::caret(23);
                v.focus_editor(window, cx);
            });
        })
        .unwrap();
    h.open();
    h.until(|v| {
        v.call_hierarchy
            .session
            .as_ref()
            .is_some_and(|s| s.tree().len() == 2)
            && v.call_hierarchy.pending.len() == 1
    });
    assert_eq!(h.names(), ["second", "new caller"]);
    h.click("call-hierarchy-disclosure-1");
    h.settled();
    assert_eq!(h.requests(PREPARE).len(), 2);
    assert_eq!(h.requests(INCOMING).len(), 3);
    assert_eq!(h.names(), ["second", "new caller"]);
    h.close();
}

#[gpui::test]
fn stale_prepare_retries_once_at_the_current_version(cx: &mut TestAppContext) {
    let mut h = running(cx);
    h.window
        .update(&mut h.visual, |_, window, cx| {
            let (id, version) = h.owner.update(cx, |v, _| {
                let id = v.documents.active.unwrap();
                let doc = v.documents.get_mut(id).unwrap();
                let version = doc.version;
                doc.version = version + 1;
                (id, version)
            });
            window.dispatch_action(actions::action(ActionId::ShowCallHierarchy), cx);
            h.owner.update(cx, |v, _| {
                v.documents.get_mut(id).unwrap().version = version
            });
        })
        .unwrap();
    h.settled();
    assert_eq!(h.requests(PREPARE).len(), 1);
    assert_eq!(h.names(), ["first", "caller"]);
    h.close();
}

fn prepare_message(cx: &mut TestAppContext, mode: &str, expected: &str) {
    let mut h = if mode == "timeout" {
        Harness::new(cx, true, true, false, Duration::from_secs(1))
    } else {
        running(cx)
    };
    h.configure("prepare", json!(mode));
    h.open();
    h.message(expected);
    assert_eq!(h.requests(PREPARE).len(), 1);
    assert!(h.requests(INCOMING).is_empty());
    h.close();
}

#[gpui::test]
fn null_prepare_shows_no_symbol(cx: &mut TestAppContext) {
    prepare_message(cx, "null", "No symbol at the caret");
}

#[gpui::test]
fn empty_prepare_shows_no_symbol(cx: &mut TestAppContext) {
    prepare_message(cx, "empty", "No symbol at the caret");
}

#[gpui::test]
fn no_provider_has_a_message_and_sends_no_requests(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, false, true, false, Duration::from_secs(5));
    h.open();
    h.message("Call hierarchy is not available for this file");
    assert!(h.requests(PREPARE).is_empty());
    assert!(h.requests(INCOMING).is_empty());
    h.close();
}

#[gpui::test]
fn no_server_has_a_message(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, true, false, false, Duration::from_secs(5));
    h.open();
    h.message("Language server is not running");
    assert!(h.requests(PREPARE).is_empty());
}

#[gpui::test]
fn remote_prepare_error_has_a_message(cx: &mut TestAppContext) {
    prepare_message(
        cx,
        "error",
        "Call hierarchy failed: prepare failed remotely",
    );
}

#[gpui::test]
fn timed_out_prepare_leaves_a_static_failure(cx: &mut TestAppContext) {
    prepare_message(
        cx,
        "timeout",
        "Call hierarchy failed: Language request timed out",
    );
}

#[gpui::test]
fn failed_child_collapses_and_shows_a_header_error(cx: &mut TestAppContext) {
    let mut h = running(cx);
    h.configure("calls", json!("error"));
    h.open();
    h.settled();
    h.click("call-hierarchy-disclosure-1");
    h.settled();
    h.owner.read_with(&h.visual, |v, _| {
        let session = v.call_hierarchy.session.as_ref().unwrap();
        assert_eq!(
            session.error.as_deref(),
            Some("Call hierarchy failed: child failed remotely")
        );
        assert!(!session.tree().rows()[1].expanded);
        assert!(!session.tree().rows()[1].loading);
    });
    assert!(h.visual.debug_bounds("call-hierarchy-error").is_some());
    h.close();
}

#[gpui::test]
fn a_recursive_row_is_marked_and_right_cannot_expand_it(cx: &mut TestAppContext) {
    let mut h = running(cx);
    h.configure("incoming", json!([{"from":item("first", &h.fixture.root.join("src/a.ts"), 0), "fromRanges":[span(0)]}]));
    h.open();
    h.settled();
    assert!(
        h.visual
            .debug_bounds("call-hierarchy-recursive-1")
            .is_some()
    );
    assert!(
        h.visual
            .debug_bounds("call-hierarchy-disclosure-1")
            .is_none()
    );
    h.click("call-hierarchy-row-1");
    h.visual.simulate_keystrokes("right");
    h.settled();
    assert_eq!(h.requests(INCOMING).len(), 1);
    h.owner.read_with(&h.visual, |v, _| {
        assert!(!v.call_hierarchy.session.as_ref().unwrap().tree().rows()[1].expanded);
    });
    h.close();
}

#[gpui::test]
fn ten_thousand_children_only_build_visible_elements(cx: &mut TestAppContext) {
    let mut h = running(cx);
    let call = json!({"from":item("caller", &h.fixture.root.join("src/caller.ts"), 0), "fromRanges":[span(0)]});
    h.configure("incoming", json!(vec![call; 10_000]));
    ROWS_RENDERED.set(0);
    h.open();
    h.settled();
    assert_eq!(h.names().len(), 10_001);
    let painted = ROWS_RENDERED.get();
    assert!(painted > 0 && painted < 200, "built {painted} row elements");
    assert!(h.visual.debug_bounds("call-hierarchy-row-10000").is_none());
    h.close();
}

#[gpui::test]
fn call_rows_show_relative_paths_through_a_symlinked_root(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, true, true, true, Duration::from_secs(5));
    h.open();
    h.settled();
    assert!(
        h.visual
            .debug_bounds("call-hierarchy-path-src/caller.ts")
            .is_some()
    );
    h.close();
}

#[gpui::test]
fn restarting_the_server_clears_pending_loads(cx: &mut TestAppContext) {
    let mut h = running(cx);
    h.configure("calls", json!("timeout"));
    h.open();
    wait(&h.visual, || h.requests(INCOMING).len() == 1);
    h.owner.update(&mut h.visual, |v, cx| {
        assert!(v.restart_language_server(cx))
    });
    h.until(|v| v.language_server_ready() && !v.lsp_restart_running);
    h.message(HINT);
    h.owner.read_with(&h.visual, |v, _| {
        assert!(v.call_hierarchy.session.is_none());
        assert!(v.call_hierarchy.pending.is_empty());
    });
    h.close();
}

#[gpui::test]
fn switching_projects_drops_pending_hierarchy_and_shuts_down_the_server(cx: &mut TestAppContext) {
    let mut h = running(cx);
    h.configure("calls", json!("timeout"));
    h.open();
    wait(&h.visual, || h.requests(INCOMING).len() == 1);
    let next: PathBuf = h.fixture.temp.path().join("next");
    fs::create_dir(&next).unwrap();
    let next = next.canonicalize().unwrap();
    let pid = h.fixture.pids()[0];
    assert!(process_group_alive(pid));
    h.window
        .update(&mut h.visual, |_, window, cx| {
            h.owner.update(cx, |v, cx| {
                v.request_project_switch(next.clone(), window, cx)
            });
        })
        .unwrap();
    wait(&h.visual, || !process_group_alive(pid));
    assert_eq!(h.requests("shutdown").len(), 1);
    let root = h.window.root(&mut h.visual).unwrap();
    let new_owner = root.read_with(&h.visual, |root, _| {
        root.view().clone().downcast::<Foundation>().unwrap()
    });
    new_owner.read_with(&h.visual, |v, _| {
        assert_eq!(v.project_root.as_ref(), Some(&next));
        assert!(v.call_hierarchy.session.is_none());
        assert!(v.call_hierarchy.pending.is_empty());
    });
    h.owner.read_with(&h.visual, |v, _| {
        assert!(v.call_hierarchy.session.is_none());
        assert!(v.call_hierarchy.pending.is_empty());
    });
    cx.quit();
    assert_eq!(h.requests("exit").len(), 1);
}

#[gpui::test]
fn stripe_and_tool_windows_menu_action_toggle_the_hint(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, true, false, false, Duration::from_secs(5));
    h.click("stripe-call-hierarchy");
    h.message(HINT);
    assert!(h.owner.read_with(&h.visual, |v, _| v.dock.showing(WINDOW)));
    h.click("stripe-call-hierarchy");
    assert!(!h.owner.read_with(&h.visual, |v, _| v.dock.showing(WINDOW)));
    let view_menu = MENUS.iter().find(|menu| menu.title == "View").unwrap();
    let action = view_menu
        .rows
        .iter()
        .find_map(|row| match row {
            Row::Submenu { rows, .. } => rows.iter().find_map(|row| match row {
                Row::Action(id @ ActionId::CallHierarchyWindow) => Some(*id),
                _ => None,
            }),
            _ => None,
        })
        .unwrap();
    for showing in [true, false] {
        h.window
            .update(&mut h.visual, |_, window, cx| {
                window.dispatch_action(actions::action(action), cx)
            })
            .unwrap();
        h.visual.run_until_parked();
        assert_eq!(
            h.owner.read_with(&h.visual, |v, _| v.dock.showing(WINDOW)),
            showing
        );
    }
}

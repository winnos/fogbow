use crate::{
    actions,
    call_hierarchy::{MARK_RANGES_VISITED, PreviewSource, ROWS_RENDERED},
    foundation::Foundation,
    state::{
        actions::ActionId,
        call_hierarchy::{Mode, PREVIEWS_CLONED},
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
        Self::start(cx, provider, running, symlink, timeout, false)
    }

    fn start(
        cx: &mut TestAppContext,
        provider: bool,
        running: bool,
        symlink: bool,
        timeout: Duration,
        hold_initialize: bool,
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
            .replace("    if method == 'initialize':", r#"    if method == 'initialize':
        import time
        while os.path.exists(log + '.hold-initialize'):
            time.sleep(0.005)"#)
            .replace("while True:\n    length", "held = None\nheld_prepare = None\nwhile True:\n    length")
            .replace("    if method == 'shutdown':", r#"    if method == 'textDocument/didChange' and held_prepare is not None:
        send(held_prepare)
        held_prepare = None
    if method in ('textDocument/prepareCallHierarchy', 'callHierarchy/incomingCalls', 'callHierarchy/outgoingCalls'):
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
                if config.get('prepare') == 'hold-first' and line == 0:
                    held_prepare = dict(id=ident, result=result)
                else:
                    send(dict(id=ident, result=result))
        elif method == 'callHierarchy/outgoingCalls':
            send(dict(id=ident, result=config['outgoing']))
        else:
            name = params['item']['name']
            result = config['incoming'] if name in ('first', 'ledgerTotal') else config['second'] if name == 'second' else []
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
        if hold_initialize {
            fs::write(fixture.log.with_extension("jsonl.hold-initialize"), "").unwrap();
        }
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
        if running && !hold_initialize {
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

fn wait(v: &VisualTestContext, mut ready: impl FnMut() -> bool) {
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

fn caller_preview_fixture(h: &Harness) -> PathBuf {
    let path = h.fixture.root.join("src/caller.ts");
    fs::write(&path, "\n  return first();\n\n  return first();\n").unwrap();
    h.configure(
        "incoming",
        json!([{"from":item("caller", &path, 0), "fromRanges":[span(1), span(3)]}]),
    );
    path
}

fn preview_source(view: &Foundation) -> Option<&crate::call_hierarchy::PreviewSource> {
    view.call_hierarchy.preview.source.as_ref()?.as_ref().ok()
}

#[gpui::test]
fn unchanged_preview_sync_clones_the_selected_ranges_once(cx: &mut TestAppContext) {
    let mut h = running(cx);
    caller_preview_fixture(&h);
    h.open();
    h.settled();
    h.visual.update(|window, app| {
        h.owner.update(app, |view, cx| {
            view.call_hierarchy
                .session
                .as_mut()
                .unwrap()
                .tree_mut()
                .move_selection(1);
            PREVIEWS_CLONED.set(0);
            for _ in 0..3 {
                view.sync_call_hierarchy_preview(window.viewport_size().width, cx);
            }
            assert_eq!(PREVIEWS_CLONED.get(), 1);
        });
    });
    h.close();
}

#[test]
fn preview_marks_only_visit_ranges_that_can_touch_the_line() {
    let line = 5_000;
    let start = line * 4;
    let buffer = tempest_text::Buffer::new(&"abc\n".repeat(10_000));
    let mut ranges: Vec<_> = (0..10_000).map(|line| line * 4 + 2..line * 4 + 3).collect();
    ranges.swap(0, line);
    ranges[line] = start..start + 1;
    let source = PreviewSource::new(buffer, ranges, 2);
    let adapter = ThemeAdapter::new(Appearance::Dark);
    let style = crate::code_preview::Style {
        a: &adapter,
        line_height: crate::theme_adapter::length(adapter.scales.typography.code_md.line),
        tab_width: 4,
        skip: 0,
        bytes: usize::MAX,
    };
    let slice = crate::code_preview::line(&source.buffer, line, &style);
    MARK_RANGES_VISITED.set(0);
    let mut highlights = source.marks(&slice).highlights;
    highlights.sort_by_key(|(range, _)| range.start);
    assert_eq!(highlights, [(0..1, false), (2..3, true)]);
    assert_eq!(MARK_RANGES_VISITED.get(), 2);
}

#[gpui::test]
fn selected_caller_highlights_all_its_call_sites_and_centres_the_first(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, true, true, false, Duration::from_secs(3));
    caller_preview_fixture(&h);
    h.open();
    h.settled();
    h.visual.simulate_keystrokes("down");
    h.until(|view| preview_source(view).is_some_and(|source| source.ranges.len() == 2));
    h.owner.read_with(&h.visual, |view, _| {
        let source = preview_source(view).unwrap();
        assert_eq!(source.current_line, 1);
        assert_eq!(source.ranges, [10..15, 29..34]);
        let a = &ThemeAdapter::new(Appearance::Dark);
        let style = crate::code_preview::Style {
            a,
            line_height: gpui::px(a.scales.typography.code_md.line),
            tab_width: 4,
            skip: 0,
            bytes: 100,
        };
        assert_eq!(
            source
                .marks(&crate::code_preview::line(&source.buffer, 1, &style))
                .highlights,
            [(9..14, true)]
        );
        assert_eq!(
            source
                .marks(&crate::code_preview::line(&source.buffer, 3, &style))
                .highlights,
            [(9..14, false)]
        );
    });
    h.close();
}

#[gpui::test]
fn selected_callee_previews_call_sites_in_the_parent_file(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, true, true, false, Duration::from_secs(3));
    h.configure(
        "outgoing",
        json!([{"to":item("callee", &h.fixture.root.join("src/caller.ts"), 0), "fromRanges":[span(1)]}]),
    );
    h.open();
    h.settled();
    h.click("call-hierarchy-callees");
    h.settled();
    h.visual.simulate_keystrokes("down");
    h.until(|view| {
        view.call_hierarchy
            .preview
            .target
            .as_ref()
            .is_some_and(|target| target.node.len() == 2)
            && view.call_hierarchy.preview.source.is_some()
    });
    h.owner.read_with(&h.visual, |view, _| {
        let source = preview_source(view).unwrap();
        assert_eq!(
            source.buffer.to_string(),
            "function first() {}\nfunction second() {}\n\n"
        );
        assert_eq!(source.current_line, 1);
    });
    h.close();
}

#[gpui::test]
fn selected_root_previews_its_declaration_selection(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, true, true, false, Duration::from_secs(3));
    h.visual.simulate_keystrokes("down");
    h.open();
    h.settled();
    h.until(|view| preview_source(view).is_some());
    h.owner.read_with(&h.visual, |view, _| {
        let source = preview_source(view).unwrap();
        assert_eq!(source.current_line, 1);
        assert_eq!(source.ranges, [29..34]);
        assert_eq!(
            source
                .buffer
                .slice(source.ranges[0].clone())
                .unwrap()
                .to_string(),
            "secon"
        );
    });
    h.close();
}

#[gpui::test]
fn a_closed_call_site_is_read_off_the_ui_thread(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, true, true, true, Duration::from_secs(3));
    let path = caller_preview_fixture(&h).canonicalize().unwrap();
    h.open();
    h.settled();
    h.visual.simulate_keystrokes("down");
    h.until(|view| preview_source(view).is_some_and(|source| source.current_line == 1));
    h.owner.read_with(&h.visual, |view, _| {
        assert_eq!(view.documents.tabs.len(), 1);
        assert_eq!(
            *view.call_hierarchy.preview.reads.lock().unwrap(),
            [(path, false)]
        );
        assert!(view.call_hierarchy.preview.pending.is_none());
    });
    assert!(
        h.visual
            .debug_bounds("call-hierarchy-preview-line-1")
            .is_some()
    );
    assert!(
        h.visual
            .debug_bounds("call-hierarchy-preview-path-src/caller.ts")
            .is_some()
    );
    h.close();
}

#[gpui::test]
fn an_open_edited_file_supplies_its_buffer_instead_of_disk(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, true, true, false, Duration::from_secs(3));
    let path = caller_preview_fixture(&h).canonicalize().unwrap();
    h.owner.update(&mut h.visual, |view, cx| {
        view.open_document(path.clone(), cx)
    });
    h.until(|view| {
        view.documents
            .active()
            .is_some_and(|doc| doc.path == path && doc.buffer.is_some())
    });
    h.visual.simulate_input("// unsaved");
    h.visual.update(|window, app| {
        h.owner.update(app, |view, cx| {
            let origin = view
                .documents
                .tabs
                .iter()
                .find(|doc| doc.name() == "a.ts")
                .unwrap()
                .id;
            view.switch_document(origin, window, cx);
        });
    });
    h.open();
    h.settled();
    h.visual.simulate_keystrokes("down");
    h.until(|view| preview_source(view).is_some_and(|source| source.current_line == 1));
    h.owner.read_with(&h.visual, |view, _| {
        assert!(
            preview_source(view)
                .unwrap()
                .buffer
                .to_string()
                .starts_with("// unsaved")
        );
        assert!(view.call_hierarchy.preview.reads.lock().unwrap().is_empty());
    });
    assert!(!fs::read_to_string(path).unwrap().contains("// unsaved"));
    h.close();
}

#[gpui::test]
fn an_edit_after_loading_callers_blocks_preview_and_navigation(cx: &mut TestAppContext) {
    let mut h = running(cx);
    let path = caller_preview_fixture(&h).canonicalize().unwrap();
    h.owner.update(&mut h.visual, |view, cx| {
        view.open_document(path.clone(), cx)
    });
    h.until(|view| {
        view.documents
            .active()
            .is_some_and(|doc| doc.path == path && doc.buffer.is_some())
    });
    h.visual.update(|window, app| {
        h.owner.update(app, |view, cx| {
            let origin = view
                .documents
                .tabs
                .iter()
                .find(|doc| doc.name() == "a.ts")
                .unwrap()
                .id;
            view.switch_document(origin, window, cx);
        });
    });
    h.open();
    h.settled();
    h.visual.update(|window, app| {
        h.owner.update(app, |view, cx| {
            let caller = view
                .documents
                .tabs
                .iter()
                .find(|doc| doc.path == path)
                .unwrap()
                .id;
            view.switch_document(caller, window, cx);
            view.focus_editor(window, cx);
        });
    });
    h.visual.simulate_input("\n");
    h.visual.simulate_keystrokes("down down end");
    let caret = h.owner.read_with(&h.visual, |view, _| {
        let doc = view.documents.active().unwrap();
        assert!(doc.version > 0);
        doc.selections.selections[0].head
    });
    h.click("call-hierarchy-row-1");
    let has_highlights = h.owner.read_with(&h.visual, |view, _| {
        preview_source(view).is_some_and(|source| !source.ranges.is_empty())
    });
    let shows_stale = h
        .visual
        .debug_bounds("call-hierarchy-preview-stale")
        .is_some();
    h.visual.simulate_keystrokes("enter");
    h.owner.read_with(&h.visual, |view, _| {
        let doc = view.documents.active().unwrap();
        let current = doc.selections.selections[0].head;
        assert_eq!((has_highlights, shows_stale, current), (false, true, caret));
        assert_eq!(
            view.call_hierarchy.session.as_ref().unwrap().error(),
            Some("Call hierarchy is out of date; press ⌃⌥H again")
        );
    });
    h.close();
}

#[gpui::test]
fn a_deleted_preview_is_unavailable_and_the_tree_still_selects_rows(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, true, true, false, Duration::from_secs(3));
    let path = caller_preview_fixture(&h);
    h.open();
    h.settled();
    fs::remove_file(path).unwrap();
    h.visual.simulate_keystrokes("down");
    h.until(|view| {
        view.call_hierarchy
            .preview
            .source
            .as_ref()
            .is_some_and(Result::is_err)
    });
    assert!(
        h.visual
            .debug_bounds("call-hierarchy-preview-unavailable")
            .is_some()
    );
    h.visual.simulate_keystrokes("up");
    h.until(|view| preview_source(view).is_some_and(|source| source.current_line == 0));
    assert!(
        h.visual
            .debug_bounds("call-hierarchy-selected-row-0")
            .is_some()
    );
    h.close();
}

#[gpui::test]
fn a_call_site_past_the_end_of_a_changed_file_is_clamped(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, true, true, false, Duration::from_secs(3));
    let path = caller_preview_fixture(&h);
    h.open();
    h.settled();
    fs::write(path, "é").unwrap();
    h.visual.simulate_keystrokes("down");
    h.until(|view| preview_source(view).is_some_and(|source| source.ranges.len() == 2));
    h.owner.read_with(&h.visual, |view, _| {
        let source = preview_source(view).unwrap();
        assert_eq!(source.ranges, vec![2..2; 2]);
        assert_eq!(source.lines, 0..1);
    });
    h.close();
}

#[gpui::test]
fn selecting_a_row_with_one_click_previews_without_moving_editor_focus_or_caret(
    cx: &mut TestAppContext,
) {
    let mut h = Harness::new(cx, true, true, false, Duration::from_secs(3));
    caller_preview_fixture(&h);
    h.open();
    h.settled();
    h.click("call-hierarchy-row-1");
    h.until(|view| preview_source(view).is_some_and(|source| source.current_line == 1));
    h.owner.read_with(&h.visual, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.name(), "a.ts");
        assert_eq!(doc.selections.selections[0].head, 0);
        assert!(view.tool_window_focused(WINDOW));
    });
    h.close();
}

#[gpui::test]
fn a_narrow_dock_hides_the_preview_but_keeps_the_tree_interactive(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, true, true, false, Duration::from_secs(3));
    let (wide, narrow) = h.visual.update(|window, app| {
        let metric = &app.global::<ThemeAdapter>().scales.metric;
        let width = metric.find_window_tree_width + metric.find_window_preview_min_width;
        let height = window.viewport_size().height;
        (
            gpui::size(gpui::px(width + 4. * metric.stripe_width), height),
            gpui::size(gpui::px(width), height),
        )
    });
    h.visual.simulate_resize(narrow);
    h.open();
    h.settled();
    assert!(h.visual.debug_bounds("call-hierarchy-preview").is_none());
    h.click("call-hierarchy-row-1");
    assert!(
        h.visual
            .debug_bounds("call-hierarchy-selected-row-1")
            .is_some()
    );
    h.visual.simulate_resize(wide);
    h.until(|view| preview_source(view).is_some());
    assert!(h.visual.debug_bounds("call-hierarchy-preview").is_some());
    h.close();
}

#[gpui::test]
fn twenty_rapid_selections_keep_one_read_and_show_the_last_file(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, true, true, false, Duration::from_secs(3));
    let mut callers = Vec::new();
    for i in 0..20 {
        let path = h.fixture.root.join(format!("src/call-{i}.ts"));
        fs::write(&path, format!("function caller_{i}() {{}}\n")).unwrap();
        callers
            .push(json!({"from":item(&format!("caller_{i}"), &path, 0), "fromRanges":[span(0)]}));
    }
    h.configure("incoming", json!(callers));
    h.open();
    h.settled();
    h.visual.update(|window, app| {
        h.owner.update(app, |view, cx| {
            for _ in 0..20 {
                view.call_hierarchy
                    .session
                    .as_mut()
                    .unwrap()
                    .tree_mut()
                    .move_selection(1);
                view.sync_call_hierarchy_preview(window.viewport_size().width, cx);
                assert!(view.call_hierarchy.preview.pending.is_some());
            }
            assert!(view.call_hierarchy.preview.reads.lock().unwrap().is_empty());
        });
    });
    h.until(|view| {
        preview_source(view)
            .is_some_and(|source| source.buffer.to_string() == "function caller_19() {}\n")
    });
    h.owner.read_with(&h.visual, |view, _| {
        let reads = view.call_hierarchy.preview.reads.lock().unwrap();
        assert_eq!(reads.len(), 1);
        assert!(reads[0].0.ends_with("src/call-19.ts"));
    });
    h.close();
}

fn assert_call_jump(h: &mut Harness, file: &str, byte: usize, origin: usize) {
    use crate::state::navigation::Direction;
    h.until(|view| {
        view.documents
            .active()
            .is_some_and(|doc| doc.name() == file && doc.selections.selections[0].head == byte)
    });
    h.owner.update(&mut h.visual, |view, _| {
        assert!(view.editor_focused());
        let back = view.history.target(Direction::Back).unwrap();
        assert!(back.key.path().ends_with("src/a.ts"));
        assert_eq!(back.byte, origin);
        view.history.moved(Direction::Back, None);
        assert!(view.history.target(Direction::Back).is_none());
    });
}

#[gpui::test]
fn enter_opens_the_closed_caller_at_its_first_call_site_with_one_back_entry(
    cx: &mut TestAppContext,
) {
    let mut h = Harness::new(cx, true, true, false, Duration::from_secs(3));
    caller_preview_fixture(&h);
    h.open();
    h.settled();
    h.visual.simulate_keystrokes("down enter");
    assert_call_jump(&mut h, "caller.ts", 10, 0);
    h.close();
}

#[gpui::test]
fn double_click_navigates_once_to_the_first_call_site(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, true, true, false, Duration::from_secs(3));
    caller_preview_fixture(&h);
    h.open();
    h.settled();
    h.click("call-hierarchy-row-1");
    let position = h
        .visual
        .debug_bounds("call-hierarchy-selected-row-1")
        .unwrap()
        .center();
    h.visual.simulate_event(gpui::MouseDownEvent {
        button: gpui::MouseButton::Left,
        position,
        modifiers: Default::default(),
        click_count: 2,
        first_mouse: false,
    });
    h.visual.simulate_event(gpui::MouseUpEvent {
        button: gpui::MouseButton::Left,
        position,
        modifiers: Default::default(),
        click_count: 2,
    });
    assert_call_jump(&mut h, "caller.ts", 10, 0);
    h.close();
}

#[gpui::test]
fn enter_on_a_root_jumps_to_its_declaration(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, true, true, false, Duration::from_secs(3));
    h.open();
    h.settled();
    h.visual.simulate_keystrokes("enter");
    assert_call_jump(&mut h, "a.ts", 9, 0);
    h.close();
}

#[gpui::test]
fn a_call_site_in_node_modules_opens_read_only(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, true, true, false, Duration::from_secs(3));
    let path = h.fixture.root.join("node_modules/pkg/index.d.ts");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "function caller(): void;\n").unwrap();
    h.configure(
        "incoming",
        json!([{"from":item("caller", &path, 0), "fromRanges":[span(0)]}]),
    );
    h.open();
    h.settled();
    h.visual.simulate_keystrokes("down enter");
    assert_call_jump(&mut h, "index.d.ts", 9, 0);
    h.owner.read_with(&h.visual, |view, _| {
        assert!(view.documents.active().unwrap().read_only_reason.is_some());
    });
    h.close();
}

#[gpui::test]
fn call_hierarchy_scenes_wait_for_the_requested_state_and_preview(cx: &mut TestAppContext) {
    use crate::state::{lsp::Event, scenes::NavScene};
    use tempest_lsp::progress::{Progress, Token};
    for kind in [
        NavScene::CallHierarchyCallers,
        NavScene::CallHierarchyCallees,
        NavScene::CallHierarchyRecursive,
        NavScene::CallHierarchyEmpty,
        NavScene::CallHierarchyError,
    ] {
        let mut h = Harness::new(cx, true, true, false, Duration::from_secs(3));
        let root = h.fixture.root.canonicalize().unwrap();
        let outline = root.join(crate::nav_scenes::OUTLINE_FILE);
        let callers = root.join(crate::nav_scenes::CALLERS_FILE);
        fs::create_dir_all(outline.parent().unwrap()).unwrap();
        fs::write(
            &outline,
            include_str!("../../../fixtures/ts-sample/src/navigation/outline.ts"),
        )
        .unwrap();
        fs::write(
            &callers,
            include_str!("../../../fixtures/ts-sample/src/navigation/callers.ts"),
        )
        .unwrap();
        let (symbol, path, line) = if kind == NavScene::CallHierarchyCallees {
            ("weeklyLedgerTotal", &callers, 2)
        } else {
            ("ledgerTotal", &outline, 24)
        };
        let root_item = item(symbol, path, line);
        h.configure("roots", json!(vec![root_item.clone(); line + 1]));
        let weekly = item("weeklyLedgerTotal", &callers, 2);
        let total = item("ledgerTotal", &outline, 24);
        h.configure("incoming", json!([{"from":weekly, "fromRanges":[span(3)]}]));
        h.configure("outgoing", json!([{"to":total, "fromRanges":[span(if kind == NavScene::CallHierarchyCallees { 3 } else { 25 })]}]));
        if kind == NavScene::CallHierarchyError {
            h.configure("prepare", json!("null"));
        }
        assert!(
            !h.owner
                .read_with(&h.visual, |view, _| view.nav_scene_ready(kind))
        );
        h.until(|view| view.lsp_status.has_progress());
        wait(&h.visual.clone(), || {
            h.visual.update(|window, app| {
                h.owner.update(app, |view, cx| {
                    view.arrange_nav_scene(kind, &root, window, cx);
                    assert!(!view.nav_scene_ready(kind));
                    view.dock.showing(WINDOW)
                })
            })
        });
        assert!(h.requests(PREPARE).is_empty());
        h.owner.update(&mut h.visual, |view, cx| {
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
        wait(&h.visual.clone(), || {
            h.visual.update(|window, app| {
                h.owner.update(app, |view, cx| {
                    if !view.nav_scene_ready(kind) {
                        view.arrange_nav_scene(kind, &root, window, cx);
                    }
                    view.nav_scene_ready(kind)
                })
            })
        });
        h.owner.read_with(&h.visual, |view, _| {
            assert!(view.language_server_settled());
            match kind {
                NavScene::CallHierarchyEmpty => {
                    assert_eq!(view.call_hierarchy.message_text(), HINT)
                }
                NavScene::CallHierarchyError => {
                    assert_eq!(view.call_hierarchy.message_text(), "No symbol at the caret")
                }
                _ => {
                    let session = view.call_hierarchy.session.as_ref().unwrap();
                    let tree = session.tree();
                    let selected = tree.selected().unwrap();
                    assert_eq!(selected.len(), 2);
                    assert_eq!(
                        tree.get(selected).unwrap().recursive,
                        kind == NavScene::CallHierarchyRecursive
                    );
                    assert!(tree.rows()[0].expanded && !tree.rows()[0].loading);
                    assert!(preview_source(view).is_some());
                }
            }
        });
        h.close();
    }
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
fn editing_while_prepare_is_in_flight_retries_at_the_new_caret(cx: &mut TestAppContext) {
    let mut h = running(cx);
    h.configure("prepare", json!("hold-first"));
    h.open();
    wait(&h.visual, || h.requests(PREPARE).len() == 1);
    h.visual.update(|window, app| {
        h.owner
            .update(app, |view, cx| view.focus_editor(window, cx));
    });
    h.visual.simulate_input("\n");
    h.settled();
    let positions: Vec<_> = h
        .requests(PREPARE)
        .into_iter()
        .map(|request| request["params"]["position"].clone())
        .collect();
    assert_eq!(
        positions,
        [
            json!({"line":0,"character":0}),
            json!({"line":1,"character":0})
        ]
    );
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
fn a_shortcut_during_startup_prepares_when_the_server_connects(cx: &mut TestAppContext) {
    let mut h = Harness::start(cx, true, true, false, Duration::from_secs(5), true);
    wait(&h.visual, || h.requests("initialize").len() == 1);
    h.owner.read_with(&h.visual, |view, _| {
        assert!(matches!(
            view.lsp_status.state,
            Some(tempest_lsp::lifecycle::State::Starting)
        ));
        assert!(!view.language_server_ready());
    });
    h.open();
    assert_eq!(
        h.owner
            .read_with(&h.visual, |view, _| view.call_hierarchy.message_text()),
        "Waiting for language server…",
    );
    h.message("Waiting for language server…");
    assert!(h.requests(PREPARE).is_empty());

    fs::remove_file(h.fixture.log.with_extension("jsonl.hold-initialize")).unwrap();
    h.until(Foundation::language_server_ready);
    h.settled();
    assert_eq!(h.requests(PREPARE).len(), 1);
    assert_eq!(h.names(), ["first", "caller"]);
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
            session.error(),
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

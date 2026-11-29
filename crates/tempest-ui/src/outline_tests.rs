use crate::{
    foundation::Foundation,
    state::{
        documents::DocumentId,
        lsp::tests::{Fixture, process_group_alive, runtime},
        outline::Status,
        theme::Appearance,
    },
    theme_adapter::ThemeAdapter,
};
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext, WindowHandle};
use gpui_component::Root;
use serde_json::{Value, json};
use std::{
    path::Path,
    time::{Duration, Instant},
};

const SOURCE: &str = "class Outer {\n    run() {}\n}\nconst leaf = 1;\n";

pub(crate) struct Harness {
    pub(crate) fixture: Fixture,
    pub(crate) owner: Entity<Foundation>,
    pub(crate) visual: VisualTestContext,
}

pub(crate) fn symbol(name: &str, kind: u32, line: u32, end: u32, children: Vec<Value>) -> Value {
    json!({"name": name, "kind": kind,
        "range": {"start": {"line": line, "character": 0}, "end": {"line": end, "character": 12}},
        "selectionRange": {"start": {"line": line, "character": 4}, "end": {"line": line, "character": 7}},
        "children": children})
}

impl Harness {
    pub(crate) fn new(cx: &mut TestAppContext) -> Self {
        Self::with_settings(cx, true)
    }

    pub(crate) fn with_default_settings(cx: &mut TestAppContext) -> Self {
        Self::with_settings(cx, false)
    }

    fn with_settings(cx: &mut TestAppContext, structure_only: bool) -> Self {
        let mut harness = Self::start_with_timeout(
            cx,
            true,
            true,
            false,
            Duration::from_secs(5),
            structure_only,
        );
        harness.until(Foundation::language_server_ready);
        harness
    }

    pub(crate) fn start(
        cx: &mut TestAppContext,
        provider: bool,
        server: bool,
        silent: bool,
    ) -> Self {
        Self::start_with_timeout(cx, provider, server, silent, Duration::from_secs(5), true)
    }

    fn start_with_timeout(
        cx: &mut TestAppContext,
        provider: bool,
        server: bool,
        silent: bool,
        timeout: Duration,
        structure_only: bool,
    ) -> Self {
        cx.executor().allow_parking();
        let mut fixture = Fixture::new(silent);
        fixture.environment.request_timeout = timeout;
        fixture.environment.log = None;
        if !server {
            std::fs::remove_file(fixture.server.with_file_name("typescript-language-server"))
                .unwrap();
        }
        let capabilities = if provider {
            "capabilities={'documentSymbolProvider':True}"
        } else {
            "capabilities={}"
        };
        let source = std::fs::read_to_string(&fixture.server)
            .unwrap()
            .replace("capabilities={}", capabilities)
            .replace(
                "while True:\n    length",
                "held = None\nwhile True:\n    length",
            )
            .replace(
                "    if method == 'shutdown':",
                r#"    if method == 'textDocument/documentSymbol':
        mode = open(log+'.mode').read() if os.path.exists(log+'.mode') else ''
        if mode != 'timeout':
            uri = message['params']['textDocument']['uri']
            suffix = '.b.answer' if uri.endswith('/b.ts') else '.answer'
            with open(log+suffix) as answer: result=json.load(answer)
            response=dict(id=message['id'],result=result)
            if mode == 'hold': held=response
            else: send(response)
    if method == 'textDocument/didChange' and held and os.path.exists(log+'.release'):
        os.remove(log+'.release')
        send(held)
        held=None
    if method == 'shutdown':"#,
            );
        std::fs::write(&fixture.server, source).unwrap();
        let path = fixture.root.join("a.ts");
        std::fs::write(&path, SOURCE).unwrap();
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
            crate::theme_adapter::register_fonts(app);
            app.bind_keys(crate::actions::key_bindings(app));
        });
        let window = cx.add_window(|window, cx| {
            let mut view = Foundation::new(window, cx);
            if structure_only {
                view.settings.breadcrumbs_enabled = false;
            }
            view.lsp_environment = fixture.environment.clone();
            view.open_project(std::fs::canonicalize(&fixture.root).unwrap(), cx);
            view.begin_folder_trust(fixture.temp.path().join("trust"), cx);
            view.open_document(path, cx);
            view.focus_editor(window, cx);
            view
        });
        let owner = window.root(cx).unwrap();
        let mut harness = Self {
            fixture,
            owner,
            visual: VisualTestContext::from_window(window.into(), cx),
        };
        harness.answer(
            ".answer",
            json!([
                symbol("Outer", 5, 0, 2, vec![symbol("run", 6, 1, 1, vec![])]),
                symbol("leaf", 13, 3, 3, vec![]),
            ]),
        );
        harness.answer(".b.answer", json!([symbol("Second", 12, 0, 0, vec![])]));
        harness.until(Foundation::trust_dialog_visible);
        harness.owner.update(&mut harness.visual, |view, cx| {
            view.answer_folder_trust(true, cx)
        });
        harness.until(|view| {
            view.documents
                .active()
                .is_some_and(|doc| doc.buffer.is_some())
        });
        harness
    }

    pub(crate) fn answer(&self, suffix: &str, value: Value) {
        self.write(suffix, &serde_json::to_vec(&value).unwrap());
    }

    pub(crate) fn write(&self, suffix: &str, bytes: &[u8]) {
        let mut path = self.fixture.log.as_os_str().to_os_string();
        path.push(suffix);
        std::fs::write(Path::new(&path), bytes).unwrap();
    }

    pub(crate) fn until(&mut self, ready: impl Fn(&Foundation) -> bool) {
        self.poll(|h| h.owner.read_with(&h.visual, |view, _| ready(view)));
    }

    fn poll(&mut self, ready: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            self.visual.run_until_parked();
            if ready(self) {
                return;
            }
            assert!(Instant::now() < deadline, "outline integration timeout");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub(crate) fn press(&mut self, keys: &str) {
        self.visual.simulate_keystrokes(keys);
        self.visual.run_until_parked();
    }

    pub(crate) fn open(&mut self, name: &str) -> DocumentId {
        let path = self.fixture.root.join(name);
        std::fs::write(&path, SOURCE).unwrap();
        self.owner
            .update(&mut self.visual, |view, cx| view.open_document(path, cx));
        self.until(|view| {
            view.documents
                .active()
                .is_some_and(|doc| doc.name() == name && doc.buffer.is_some())
        });
        self.document()
    }

    pub(crate) fn document(&self) -> DocumentId {
        self.owner
            .read_with(&self.visual, |view, _| view.documents.active.unwrap())
    }

    pub(crate) fn switch(&mut self, id: DocumentId) {
        let owner = self.owner.clone();
        self.visual.update(|window, app| {
            owner.update(app, |view, cx| view.switch_document(id, window, cx))
        });
        self.visual.run_until_parked();
    }

    pub(crate) fn edit(&mut self, text: &str) {
        let owner = self.owner.clone();
        self.visual
            .update(|window, app| owner.update(app, |view, cx| view.focus_editor(window, cx)));
        self.visual.simulate_input(text);
        self.visual.run_until_parked();
    }

    fn advance(&mut self, ms: u64) {
        self.visual
            .executor()
            .advance_clock(Duration::from_millis(ms));
        self.visual.run_until_parked();
    }

    fn requests(&self) -> usize {
        self.fixture
            .messages()
            .iter()
            .filter(|msg| msg["method"] == "textDocument/documentSymbol")
            .count()
    }

    fn wait_for_requests(&mut self, count: usize) {
        self.poll(|h| h.requests() >= count);
        assert_eq!(self.requests(), count);
    }

    pub(crate) fn ready(&mut self) {
        self.until(|view| view.active_outline().0 == Status::Ready);
    }

    fn wait_for_fresh_outline(&mut self) {
        self.until(|view| {
            view.active_outline()
                .1
                .is_some_and(|outline| outline.version == view.documents.active().unwrap().version)
        });
    }

    pub(crate) fn close(&mut self) {
        if let Some(session) = self.owner.update(&mut self.visual, |view, _| {
            view.take_language_server_for_shutdown()
        }) {
            runtime().block_on(session.shutdown());
        }
    }
}

#[gpui::test]
fn sends_no_request_until_a_surface_wants_the_outline(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.edit("x");
    h.advance(600);
    h.poll(|h| {
        h.fixture
            .messages()
            .iter()
            .any(|msg| msg["method"] == "textDocument/didChange")
    });
    assert_eq!(h.requests(), 0);
    h.close();
}

#[gpui::test]
fn opening_structure_requests_the_active_outline_once(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.press("cmd-7");
    h.ready();
    h.advance(600);
    assert_eq!(h.requests(), 1);
    h.close();
}

#[gpui::test]
fn typing_waits_for_three_hundred_milliseconds_after_the_last_edit(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.press("cmd-7");
    h.ready();
    h.edit("a");
    h.advance(200);
    h.edit("b");
    h.advance(299);
    let id = h.document();
    h.owner.read_with(&h.visual, |view, _| {
        assert!(!view.outline.request_pending(id))
    });
    assert_eq!(h.requests(), 1);
    h.advance(1);
    h.wait_for_fresh_outline();
    assert_eq!(h.requests(), 2);
    h.close();
}

#[gpui::test]
fn edits_during_a_request_queue_only_the_latest_version(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.write(".mode", b"hold");
    h.press("cmd-7");
    h.wait_for_requests(1);
    h.edit("a");
    h.edit("b");
    h.advance(300);
    assert_eq!(h.requests(), 1);
    h.write(".release", b"");
    h.write(".mode", b"");
    h.edit("c");
    h.advance(300);
    h.wait_for_fresh_outline();
    assert_eq!(h.requests(), 2);
    h.close();
}

#[gpui::test]
fn adopts_an_older_answer_until_the_follow_up_is_ready(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.write(".mode", b"hold");
    h.press("cmd-7");
    h.wait_for_requests(1);
    h.write(".release", b"");
    h.edit("x");
    h.ready();
    h.owner.read_with(&h.visual, |view, _| {
        let old = view.active_outline().1.unwrap();
        assert_eq!(old.version + 1, view.documents.active().unwrap().version);
        assert_eq!(old.data.nodes[0].name, "Outer");
        assert_eq!(old.snapshot_byte(1), 0);
    });
    h.answer(".answer", json!([symbol("Updated", 5, 0, 0, vec![])]));
    h.write(".mode", b"");
    h.advance(300);
    h.wait_for_fresh_outline();
    h.owner.read_with(&h.visual, |view, _| {
        let fresh = view.active_outline().1.unwrap();
        assert_eq!(fresh.data.nodes[0].name, "Updated");
        assert!(fresh.shifts.is_empty());
    });
    h.close();
}

#[gpui::test]
fn restarting_the_server_discards_its_pending_answer_and_refetches(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.write(".mode", b"hold");
    h.press("cmd-7");
    h.wait_for_requests(1);
    h.write(".mode", b"");
    h.answer(".answer", json!([symbol("Restarted", 12, 0, 0, vec![])]));
    h.owner.update(&mut h.visual, |view, cx| {
        assert!(view.restart_language_server(cx))
    });
    h.ready();
    assert_eq!(h.requests(), 2);
    h.owner.read_with(&h.visual, |view, _| {
        assert_eq!(
            view.active_outline().1.unwrap().data.nodes[0].name,
            "Restarted"
        );
    });
    h.close();
}

#[gpui::test]
fn closing_a_tab_removes_the_cached_outline(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    let id = h.document();
    h.press("cmd-7");
    h.ready();
    let key = h.owner.read_with(&h.visual, |view, _| {
        view.documents.get(id).unwrap().key().unwrap().clone()
    });
    h.owner.update(&mut h.visual, |view, cx| {
        assert!(view.outline_for(&key).is_some());
        view.close_document(id, cx);
    });
    h.until(|view| !view.outline.contains(id));
    h.owner.read_with(&h.visual, |view, _| {
        assert!(view.outline_for(&key).is_none())
    });
    h.close();
}

#[gpui::test]
fn unanswered_requests_leave_the_editor_responsive(cx: &mut TestAppContext) {
    let mut h = Harness::start_with_timeout(cx, true, true, false, Duration::from_secs(1), true);
    h.until(Foundation::language_server_ready);
    let id = h.document();
    h.write(".mode", b"timeout");
    h.press("cmd-7");
    h.wait_for_requests(1);
    h.edit("x");
    h.owner.read_with(&h.visual, |view, _| {
        assert!(view.outline.request_pending(id));
        assert!(
            view.documents
                .active()
                .unwrap()
                .buffer
                .as_ref()
                .unwrap()
                .to_string()
                .starts_with('x')
        );
    });
    h.until(|view| view.active_outline().0 == Status::Unavailable);
    h.close();
}

#[gpui::test]
fn a_failed_outline_request_retries_when_returning_to_the_tab(cx: &mut TestAppContext) {
    let mut h = Harness::start_with_timeout(cx, true, true, false, Duration::from_secs(1), true);
    h.until(Foundation::language_server_ready);
    let first = h.document();
    h.write(".mode", b"timeout");
    h.press("cmd-7");
    h.wait_for_requests(1);
    h.until(|view| view.active_outline().0 == Status::Unavailable);
    h.write(".mode", b"");
    h.open("notes.txt");
    h.until(|view| view.outline_wanted() && view.active_outline().0 == Status::NoLanguage);
    h.switch(first);
    h.wait_for_requests(2);
    h.ready();
    h.close();
}

#[gpui::test]
fn a_failed_outline_request_retries_when_structure_reopens(cx: &mut TestAppContext) {
    let mut h = Harness::start_with_timeout(cx, true, true, false, Duration::from_secs(1), true);
    h.until(Foundation::language_server_ready);
    h.write(".mode", b"timeout");
    h.press("cmd-7");
    h.wait_for_requests(1);
    h.until(|view| view.active_outline().0 == Status::Unavailable);
    h.write(".mode", b"");
    h.press("cmd-7");
    h.until(|view| !view.outline_wanted());
    h.press("cmd-7");
    h.wait_for_requests(2);
    h.ready();
    h.close();
}

#[gpui::test]
fn quitting_with_a_pending_outline_request_shuts_the_server_down(cx: &mut TestAppContext) {
    let mut h = Harness::start_with_timeout(cx, true, true, false, Duration::from_secs(60), true);
    h.until(Foundation::language_server_ready);
    let id = h.document();
    h.write(".mode", b"timeout");
    h.press("cmd-7");
    h.wait_for_requests(1);
    h.owner.read_with(&h.visual, |view, _| {
        assert!(view.outline.request_pending(id))
    });
    let pid = h.fixture.pids()[0];
    assert!(process_group_alive(pid));
    let started = Instant::now();
    cx.quit();
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "quit waited {:?} on an unanswered outline request",
        started.elapsed()
    );
    assert!(!process_group_alive(pid));
    let messages = h.fixture.messages();
    let count = |method: &str| messages.iter().filter(|m| m["method"] == method).count();
    assert_eq!((count("shutdown"), count("exit")), (1, 1));
}

struct Switching {
    fixture: Fixture,
    owner: Entity<Foundation>,
    window: WindowHandle<Root>,
    visual: VisualTestContext,
    document: DocumentId,
}

impl Switching {
    /// Default settings: the breadcrumb strip asks for the outline, which the
    /// server never answers.
    fn pending(cx: &mut TestAppContext) -> Self {
        cx.executor().allow_parking();
        let mut fixture = Fixture::new(false);
        fixture.environment.log = None;
        fixture.environment.request_timeout = Duration::from_secs(60);
        let script = std::fs::read_to_string(&fixture.server).unwrap().replace(
            "capabilities={}",
            "capabilities={'documentSymbolProvider':True}",
        );
        std::fs::write(&fixture.server, script).unwrap();
        let root = fixture.root.canonicalize().unwrap();
        let path = root.join("a.ts");
        std::fs::write(&path, SOURCE).unwrap();
        let dir = fixture.temp.path().join("support");
        tempest_project::TrustStore::load(&dir)
            .trust(&root)
            .unwrap();
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
            crate::theme_adapter::register_fonts(app);
            app.bind_keys(crate::actions::key_bindings(app));
            crate::project_switch::install(dir.clone(), &root, |_| {}, app);
        });
        let environment = fixture.environment.clone();
        let window = cx.add_window(|window, cx| {
            let owner = cx.new(|cx| {
                let mut view = Foundation::new(window, cx);
                view.lsp_environment = environment;
                view.open_project(root, cx);
                view.begin_folder_trust(dir, cx);
                view.open_document(path, cx);
                view.focus_editor(window, cx);
                view
            });
            Root::new(owner, window, cx)
        });
        let owner = window.root(cx).unwrap().read_with(cx, |root, _| {
            root.view().clone().downcast::<Foundation>().unwrap()
        });
        let mut switching = Self {
            fixture,
            owner,
            window,
            visual: VisualTestContext::from_window(window.into(), cx),
            document: DocumentId::default(),
        };
        switching.until(|s| {
            s.owner.read_with(&s.visual, |view, _| {
                view.documents
                    .active
                    .is_some_and(|id| view.outline.request_pending(id))
            })
        });
        switching.document = switching
            .owner
            .read_with(&switching.visual, |view, _| view.documents.active.unwrap());
        let requests = switching
            .fixture
            .messages()
            .iter()
            .filter(|m| m["method"] == "textDocument/documentSymbol")
            .count();
        assert_eq!(requests, 1);
        switching
    }

    fn until(&mut self, mut ready: impl FnMut(&mut Self) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            self.visual.run_until_parked();
            if ready(self) {
                return;
            }
            assert!(Instant::now() < deadline, "project switch did not settle");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn switch(&mut self) -> Entity<Foundation> {
        let next = self.fixture.temp.path().join("next");
        std::fs::create_dir(&next).unwrap();
        let next = next.canonicalize().unwrap();
        let owner = self.owner.clone();
        self.window
            .update(&mut self.visual, |_, window, cx| {
                owner.update(cx, |view, cx| {
                    view.request_project_switch(next.clone(), window, cx)
                });
            })
            .unwrap();
        self.until(|s| {
            let window = s.window;
            let root = window.root(&mut s.visual).unwrap();
            root.read_with(&s.visual, |root, _| root.view().clone())
                .downcast::<Foundation>()
                .is_ok_and(|view| {
                    view.read_with(&s.visual, |v, _| v.project_root.as_ref() == Some(&next))
                })
        });
        let root = self.window.root(&mut self.visual).unwrap();
        root.read_with(&self.visual, |root, _| {
            root.view().clone().downcast::<Foundation>().unwrap()
        })
    }
}

#[gpui::test]
fn switching_projects_with_a_pending_outline_request_shuts_the_server_down(
    cx: &mut TestAppContext,
) {
    let mut s = Switching::pending(cx);
    let pid = s.fixture.pids()[0];
    assert!(process_group_alive(pid));
    let next = s.switch();
    s.until(|_| !process_group_alive(pid));
    let id = s.document;
    s.owner.read_with(&s.visual, |view, _| {
        assert!(!view.outline.request_pending(id));
        assert!(!view.outline.contains(id));
    });
    next.read_with(&s.visual, |view, _| {
        assert!(view.documents.active.is_none());
        assert!(!view.outline.contains(id));
    });
    let messages = s.fixture.messages();
    assert_eq!(
        messages
            .iter()
            .filter(|m| m["method"] == "shutdown")
            .count(),
        1
    );
    cx.quit();
    assert!(s.fixture.messages().iter().any(|m| m["method"] == "exit"));
}

#[gpui::test]
fn recent_locations_do_not_follow_a_project_switch(cx: &mut TestAppContext) {
    let mut s = Switching::pending(cx);
    let place = s.owner.read_with(&s.visual, |view, _| {
        crate::state::navigation::Location::active(&view.documents).unwrap()
    });
    s.owner
        .update(&mut s.visual, |view, _| view.history.record_visit(place));
    s.visual.simulate_keystrokes("cmd-shift-e");
    s.visual.run_until_parked();
    s.owner.read_with(&s.visual, |view, _| {
        assert!(!view.recent_locations().unwrap().entries.is_empty())
    });
    s.visual.simulate_keystrokes("escape");
    s.visual.run_until_parked();
    let next = s.switch();
    s.until(|s| next.read_with(&s.visual, |view, _| view.trust_dialog_visible()));
    next.update(&mut s.visual, |view, cx| view.answer_folder_trust(true, cx));
    s.until(|s| next.read_with(&s.visual, |view, _| view.dialog.is_none()));
    // The new workbench has no focused element yet, so open the popup directly.
    s.window
        .update(&mut s.visual, |_, window, cx| {
            next.update(cx, |view, cx| view.open_recent_locations(window, cx))
        })
        .unwrap();
    s.visual.run_until_parked();
    next.read_with(&s.visual, |view, _| {
        assert!(view.recent_locations().unwrap().entries.is_empty())
    });
    assert!(s.visual.debug_bounds("No recent locations").is_some());
    cx.quit();
}

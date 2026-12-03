use crate::{
    foundation::Foundation,
    state::{
        analysis::Level,
        editor_groups::Axis,
        lsp::{Command, tests::Fixture},
        theme::Appearance,
    },
    theme_adapter::ThemeAdapter,
};
use gpui::{Entity, TestAppContext, VisualTestContext};
use std::{
    fs,
    time::{Duration, Instant},
};
use tempest_text::{EditCommand, EditKind};

const MIDDLE: usize = 100;
const LATE: usize = 200;
const REFERENCES: &str = "textDocument/references";
const IMPLEMENTATION: &str = "textDocument/implementation";

thread_local! {
    static PAINTED: std::cell::RefCell<Vec<(usize, String)>> = const { std::cell::RefCell::new(Vec::new()) };
}

pub(crate) fn observe_paint(display: usize, label: &str) {
    PAINTED.with_borrow_mut(|painted| painted.push((display, label.to_owned())));
}

struct Harness {
    fixture: Fixture,
    owner: Entity<Foundation>,
    visual: VisualTestContext,
}

impl Harness {
    fn new(cx: &mut TestAppContext, enabled: bool) -> Self {
        cx.executor().allow_parking();
        let fixture = Fixture::new(false);
        let script = fs::read_to_string(&fixture.server).unwrap()
            .replace("capabilities={}", "capabilities={'documentSymbolProvider':True,'referencesProvider':True,'implementationProvider':True}")
            .replace("while True:\n    length = None", "held = []\nwhile True:\n    length = None")
            .replace("    if method == 'textDocument/didSave':", r#"    if method == 'textDocument/documentSymbol':
        shift = int(os.path.exists(log + '.shift'))
        def position(row, column):
            return dict(line=row+shift, character=column)
        def symbol(name, kind, row, column):
            return dict(name=name, kind=kind, range=dict(start=position(row,0), end=position(row,19)), selectionRange=dict(start=position(row,column), end=position(row,column+1)))
        send(dict(id=message['id'], result=[symbol('I',11,0,10),symbol('near',12,1,9),symbol('middle',12,100,9),symbol('late',12,200,9)]))
    if method in ('textDocument/references', 'textDocument/implementation'):
        params = message['params']
        uri = params['textDocument']['uri']
        def location(start, uri=uri):
            return dict(uri=uri, range=dict(start=start,end=dict(line=start['line'], character=start['character']+1)))
        if method == 'textDocument/references':
            count = int(open(log + '.refs').read()) if os.path.exists(log + '.refs') else 1
            result = [location(dict(line=10+i,character=0)) for i in range(count)]
        else:
            result = [location(params['position']), location(dict(line=0,character=0),uri.replace('a.ts','other.ts'))]
        response = dict(id=message['id'], result=result)
        if os.path.exists(log + '.hold'):
            held.append(response)
        else:
            send(response)
    if method == 'textDocument/didSave':
        for response in held:
            send(response)
        held.clear()
    if method == 'unused-save':"#);
        fs::write(&fixture.server, script).unwrap();
        let path = fixture.root.join("a.ts");
        let text = (0..=220)
            .map(|row| match row {
                0 => "interface I {}",
                1 => "function near() {}",
                MIDDLE => "function middle() {}",
                LATE => "function late() {}",
                _ => "",
            })
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(&path, text).unwrap();
        fs::write(fixture.root.join("other.ts"), "export class Other {}\n").unwrap();
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
            crate::theme_adapter::register_fonts(app);
        });
        let window = cx.add_window(|window, cx| {
            let mut view = Foundation::new(window, cx);
            view.settings.code_vision_enabled = enabled;
            view.settings.breadcrumbs_enabled = false;
            view.lsp_environment = fixture.environment.clone();
            view.open_project(fixture.root.clone(), cx);
            view.begin_folder_trust(fixture.temp.path().join("trust"), cx);
            view.open_document(path, cx);
            view.focus_editor(window, cx);
            view
        });
        let mut harness = Self {
            fixture,
            owner: window.root(cx).unwrap(),
            visual: VisualTestContext::from_window(window.into(), cx),
        };
        harness.until(|h| h.read(Foundation::trust_dialog_visible));
        harness.owner.update(&mut harness.visual, |view, cx| {
            view.answer_folder_trust(true, cx)
        });
        harness.until(|h| h.read(Foundation::language_server_ready));
        harness
    }

    fn read<T>(&self, f: impl FnOnce(&Foundation) -> T) -> T {
        self.owner.read_with(&self.visual, |view, _| f(view))
    }

    fn draw(&mut self) {
        PAINTED.with_borrow_mut(Vec::clear);
        self.visual.update(|window, app| {
            window.refresh();
            window.draw(app).clear(app);
        });
        self.visual.run_until_parked();
    }

    #[track_caller]
    fn until(&mut self, ready: impl Fn(&Self) -> bool) {
        let end = Instant::now() + Duration::from_secs(8);
        loop {
            self.draw();
            if ready(self) {
                return;
            }
            assert!(
                Instant::now() < end,
                "code vision wait timed out; requests {:?}",
                self.requests()
            );
            std::thread::yield_now();
        }
    }

    fn advance(&mut self, ms: u64) {
        self.visual
            .executor()
            .advance_clock(Duration::from_millis(ms));
        self.draw();
    }

    fn requests(&self) -> Vec<(String, u64)> {
        self.fixture
            .messages()
            .iter()
            .filter_map(|message| {
                let method = message["method"].as_str()?;
                matches!(method, REFERENCES | IMPLEMENTATION).then(|| {
                    (
                        method.to_owned(),
                        message["params"]["position"]["line"].as_u64().unwrap(),
                    )
                })
            })
            .collect()
    }

    fn count(&self, line: usize) -> Option<String> {
        self.read(|view| view.code_vision_label(view.documents.active.unwrap(), line))
    }

    fn rows(&self) -> Vec<Vec<usize>> {
        self.read(|view| {
            view.documents
                .active()
                .unwrap()
                .view_folds()
                .map(|folds| folds.map().lens_lines().collect())
                .collect()
        })
    }

    fn scroll(&mut self, pane: Option<crate::state::editor_groups::GroupId>, line: usize) {
        self.visual.update(|_, app| {
            let height = app.global::<ThemeAdapter>().scales.typography.code_md.line;
            self.owner.update(app, |view, cx| {
                let doc = view.documents.active().unwrap();
                let pane = pane.unwrap_or(doc.views.live);
                let display = doc.view_of(pane).folds.map().to_display(line);
                doc.view_of(pane)
                    .viewport
                    .borrow_mut()
                    .scroll_to(0., display as f32 * height);
                cx.notify();
            });
        });
        self.draw();
    }

    fn marker(&self, suffix: &str) -> std::path::PathBuf {
        self.fixture.log.with_extension(format!("jsonl.{suffix}"))
    }

    fn release(&mut self) {
        fs::remove_file(self.marker("hold")).unwrap();
        self.owner.update(&mut self.visual, |view, _| {
            let key = view.documents.active().unwrap().key().unwrap().clone();
            view.lsp_session.as_ref().unwrap().send(Command::Save(key));
        });
        self.until(|h| {
            h.fixture
                .messages()
                .iter()
                .any(|message| message["method"] == "textDocument/didSave")
        });
    }

    fn outline_current(&self) -> bool {
        self.read(|view| {
            view.active_outline()
                .1
                .is_some_and(|outline| outline.version == view.documents.active().unwrap().version)
        })
    }

    fn shutdown(mut self) {
        let session = self.owner.update(&mut self.visual, |view, _| {
            view.take_language_server_for_shutdown()
        });
        if let Some(session) = session {
            crate::state::lsp::tests::runtime().block_on(session.shutdown());
        }
    }
}

#[gpui::test]
fn code_vision_counts_only_visible_rows_and_uses_its_own_busy_state(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, false);
    fs::write(h.marker("hold"), "").unwrap();
    h.owner.update(&mut h.visual, |view, cx| {
        view.settings.code_vision_enabled = true;
        cx.notify();
    });
    h.until(|h| h.requests().len() == 2);
    let mut pending = h.requests();
    pending.sort();
    assert_eq!(
        pending,
        [(IMPLEMENTATION.into(), 0), (REFERENCES.into(), 0)]
    );
    assert_eq!(h.rows(), [vec![0, 1, MIDDLE, LATE]]);
    assert!(h.count(0).is_none());
    h.read(|view| {
        assert!(view.code_vision.pending());
        assert!(!view.definition_pending());
        assert!(view.popup.is_none());
        assert!(view.find_window.window.active().is_none());
    });
    h.release();
    h.until(|h| h.read(Foundation::code_vision_settled));
    assert_eq!(h.count(0).as_deref(), Some("1 usage    1 implementation"));
    assert_eq!(h.count(1).as_deref(), Some("1 usage"));
    h.draw();
    assert!(PAINTED.with_borrow(|painted| {
        painted
            .iter()
            .any(|(row, label)| *row == 0 && label == "1 usage    1 implementation")
    }));
    assert!(h.count(MIDDLE).is_none());
    assert!(h.count(LATE).is_none());
    assert_eq!(h.requests().len(), 3);

    h.scroll(None, MIDDLE);
    h.advance(399);
    assert_eq!(h.requests().len(), 3);
    h.advance(1);
    h.until(|h| h.count(MIDDLE).is_some());
    assert_eq!(
        h.requests().last(),
        Some(&(REFERENCES.into(), MIDDLE as u64))
    );
    assert!(h.count(LATE).is_none());
    h.shutdown();
}

#[gpui::test]
fn code_vision_edit_cancels_stale_replies_and_waits_for_debounce(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, true);
    h.until(|h| h.read(Foundation::code_vision_settled));
    let baseline = h.requests().len();
    fs::write(h.marker("hold"), "").unwrap();
    fs::write(h.marker("refs"), "9").unwrap();
    h.owner
        .update(&mut h.visual, |view, cx| view.invalidate_code_vision(cx));
    h.until(|h| h.requests().len() == baseline + 2);

    fs::write(h.marker("shift"), "").unwrap();
    h.owner.update(&mut h.visual, |view, cx| {
        view.select_at(0, false, false, cx);
        view.edit(EditCommand::Insert("\n"), EditKind::Isolated, cx);
    });
    h.draw();
    assert_eq!(h.count(1).as_deref(), Some("1 usage    1 implementation"));
    h.release();
    fs::write(h.marker("refs"), "2").unwrap();
    h.advance(300);
    h.until(Harness::outline_current);
    h.advance(699);
    assert_eq!(h.requests().len(), baseline + 2);
    assert_eq!(h.count(1).as_deref(), Some("1 usage    1 implementation"));
    h.advance(1);
    h.until(|h| h.count(1).as_deref() == Some("2 usages    1 implementation"));
    assert!(
        h.fixture
            .messages()
            .iter()
            .any(|message| message["method"] == "$/cancelRequest")
    );
    h.shutdown();
}

#[gpui::test]
fn code_vision_split_shares_rows_but_queries_only_the_focused_view(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, false);
    let parked = h.read(|view| view.documents.groups.focused());
    h.visual.update(|window, app| {
        h.owner.update(app, |view, cx| {
            view.split_editor_group(Axis::Horizontal, window, cx);
            view.settings.code_vision_enabled = true;
            cx.notify();
        });
    });
    h.until(|h| h.read(Foundation::code_vision_settled));
    assert_eq!(
        h.rows(),
        [vec![0, 1, MIDDLE, LATE], vec![0, 1, MIDDLE, LATE]]
    );
    let baseline = h.requests().len();
    h.scroll(Some(parked), MIDDLE);
    h.advance(400);
    assert_eq!(h.requests().len(), baseline);
    assert!(h.count(MIDDLE).is_none());

    fs::write(h.marker("shift"), "").unwrap();
    h.owner.update(&mut h.visual, |view, cx| {
        view.select_at(0, false, false, cx);
        view.edit(EditCommand::Insert("\n"), EditKind::Isolated, cx);
    });
    h.draw();
    h.advance(300);
    h.until(Harness::outline_current);
    assert_eq!(
        h.rows(),
        [
            vec![1, 2, MIDDLE + 1, LATE + 1],
            vec![1, 2, MIDDLE + 1, LATE + 1]
        ]
    );
    h.owner
        .update(&mut h.visual, |view, cx| view.set_power_save(true, cx));
    h.draw();
    assert!(h.rows().iter().all(Vec::is_empty));
    h.shutdown();
}

#[gpui::test]
fn code_vision_gates_cancel_the_queue_and_remove_lens_space(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, true);
    h.until(|h| h.read(Foundation::code_vision_settled));
    fs::write(h.marker("hold"), "").unwrap();
    h.scroll(None, MIDDLE);
    h.advance(400);
    h.until(|h| h.requests().iter().any(|(_, row)| *row == MIDDLE as u64));
    h.owner
        .update(&mut h.visual, |view, cx| view.set_power_save(true, cx));
    h.draw();
    assert_eq!(h.rows(), [Vec::<usize>::new()]);
    assert!(!h.read(|view| view.code_vision.pending()));
    let baseline = h.requests().len();
    h.scroll(None, LATE);
    h.advance(1_000);
    assert_eq!(h.requests().len(), baseline);

    h.release();
    h.owner
        .update(&mut h.visual, |view, cx| view.set_power_save(false, cx));
    h.until(|h| h.read(Foundation::code_vision_settled));
    let baseline = h.requests().len();
    h.owner.update(&mut h.visual, |view, cx| {
        view.set_highlighting_level(Level::Syntax, cx)
    });
    h.draw();
    h.advance(1_000);
    assert_eq!(h.rows(), [Vec::<usize>::new()]);
    assert_eq!(h.requests().len(), baseline);

    h.owner.update(&mut h.visual, |view, cx| {
        view.set_highlighting_level(Level::All, cx)
    });
    h.until(|h| h.read(Foundation::code_vision_settled));
    let baseline = h.requests().len();
    h.owner.update(&mut h.visual, |view, cx| {
        view.settings.code_vision_enabled = false;
        cx.notify();
    });
    h.draw();
    h.advance(1_000);
    assert_eq!(h.rows(), [Vec::<usize>::new()]);
    assert_eq!(h.requests().len(), baseline);
    h.shutdown();
}

#[gpui::test]
fn code_vision_project_switch_drops_queued_and_in_flight_requests(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, false);
    fs::write(h.marker("hold"), "").unwrap();
    h.owner.update(&mut h.visual, |view, cx| {
        view.settings.code_vision_enabled = true;
        cx.notify();
    });
    h.until(|h| h.requests().len() == 2);
    let another = h.fixture.temp.path().join("another-project");
    fs::create_dir(&another).unwrap();
    h.owner.update(&mut h.visual, |view, cx| {
        view.open_project(another, cx);
        assert!(!view.code_vision.pending());
        assert!(!view.documents.active().unwrap().folds.map().has_lenses());
    });
    h.shutdown();
}

#[gpui::test]
fn code_vision_refreshes_counts_after_saves_and_project_file_changes(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, true);
    h.until(|h| h.read(Foundation::code_vision_settled));
    fs::write(h.marker("refs"), "2").unwrap();
    h.owner.update(&mut h.visual, |view, cx| {
        // Emit through the same tree subscription used for project watcher events.
        let change = tempest_project::ProjectChange {
            path: "another.ts".into(),
            kind: tempest_project::ChangeKind::Changed,
        };
        view.project.as_ref().unwrap().update(cx, |_, cx| {
            cx.emit(crate::tree::ProjectFilesChanged(vec![change].into()));
        });
    });
    h.until(|h| h.count(1).as_deref() == Some("2 usages"));

    let generation = h.read(|view| view.code_vision.generation());
    h.owner.update(&mut h.visual, |view, cx| {
        let id = view.documents.active.unwrap();
        view.select_at(14, false, false, cx);
        view.edit(EditCommand::Insert(" // saved"), EditKind::Isolated, cx);
        view.save_document(id, cx);
    });
    h.until(|h| {
        h.read(|view| {
            view.code_vision.generation() > generation && !view.documents.active().unwrap().dirty
        })
    });
    assert!(
        fs::read_to_string(h.fixture.root.join("a.ts"))
            .unwrap()
            .starts_with("interface I {} // saved")
    );

    h.shutdown();
}

use crate::{
    foundation::Foundation,
    refactor::Origin,
    state::{
        documents::DocumentId,
        lsp::{
            Query,
            tests::{Fixture, assert_process_groups_stopped, runtime},
        },
        refactor::{EditPlan, Sources, resolve},
        theme::Appearance,
    },
    theme_adapter::ThemeAdapter,
};
use gpui::{App, Context, Entity, EntityInputHandler, TestAppContext, VisualTestContext, Window};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use tempest_lsp::{
    code_action::{Action, Purpose},
    lifecycle::Encoding,
    sync::path_to_uri,
    workspace_edit,
};

const COMMAND: &str = "_typescript.applyFixAllCodeAction";

pub(crate) struct Workbench {
    pub(crate) root: PathBuf,
    owner: Entity<Foundation>,
    pub(crate) visual: VisualTestContext,
}

impl Workbench {
    pub(crate) fn new(root: &Path, cx: &mut TestAppContext) -> Self {
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
            crate::theme_adapter::register_fonts(app);
            app.bind_keys(crate::actions::key_bindings(app));
        });
        let window = cx.add_window(|window, cx| {
            let mut view = Foundation::new(window, cx);
            view.show_shell(cx);
            view.open_project(root.to_owned(), cx);
            view.focus_editor(window, cx);
            view
        });
        let owner = window.root(cx).unwrap();
        let mut work = Self {
            root: root.canonicalize().unwrap(),
            owner,
            visual: VisualTestContext::from_window(window.into(), cx),
        };
        work.settle();
        work
    }

    pub(crate) fn update<R>(
        &mut self,
        f: impl FnOnce(&mut Foundation, &mut Window, &mut Context<Foundation>) -> R,
    ) -> R {
        self.visual
            .update(|window, cx| self.owner.update(cx, |view, cx| f(view, window, cx)))
    }

    pub(crate) fn read<R>(&self, f: impl FnOnce(&Foundation, &App) -> R) -> R {
        self.owner.read_with(&self.visual, f)
    }

    pub(crate) fn settle(&mut self) {
        self.visual.run_until_parked();
    }

    pub(crate) fn until(&mut self, message: &str, mut condition: impl FnMut(&Self) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            self.settle();
            if condition(self) {
                return;
            }
            assert!(Instant::now() < deadline, "{message}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    pub(crate) fn open(&mut self, path: &Path) -> DocumentId {
        self.update(|view, window, cx| {
            view.open_document(path.to_owned(), cx);
            view.focus_editor(window, cx);
        });
        self.until("document did not open", |work| {
            work.read(|view, _| {
                view.documents
                    .active()
                    .is_some_and(|doc| doc.matches_file_path(path) && doc.file.is_some())
            })
        });
        self.read(|view, _| view.documents.active.unwrap())
    }

    pub(crate) fn keys(&mut self, keys: &str) {
        self.visual.simulate_keystrokes(keys);
        self.settle();
    }

    pub(crate) fn bounds(&mut self, selector: &'static str) -> Option<gpui::Bounds<gpui::Pixels>> {
        self.visual.debug_bounds(selector)
    }

    pub(crate) fn click(&mut self, selector: &'static str) {
        let position = self
            .bounds(selector)
            .unwrap_or_else(|| panic!("missing {selector}"))
            .center();
        crate::git_gutter_tests::click(&mut self.visual, position);
        self.settle();
    }

    pub(crate) fn mark(&mut self, text: &str) {
        self.update(|view, window, cx| {
            view.replace_and_mark_text_in_range(None, text, None, window, cx)
        });
        self.settle();
    }

    pub(crate) fn text(&self, id: DocumentId) -> String {
        self.read(|view, _| {
            view.documents
                .get(id)
                .unwrap()
                .buffer
                .as_ref()
                .unwrap()
                .serialize()
        })
    }

    pub(crate) fn write(&self, name: &str, text: impl AsRef<[u8]>) -> PathBuf {
        let path = self.root.join(name);
        fs::write(&path, text).unwrap();
        path
    }

    pub(crate) fn plan(&self, edit: Value) -> EditPlan {
        let sources = self.read(|view, _| Sources::capture(&view.documents, |_| None));
        resolve(
            &workspace_edit::parse(&edit).unwrap(),
            Encoding::Utf16,
            &sources,
            &self.root,
        )
        .unwrap()
    }

    pub(crate) fn apply(&mut self, plan: EditPlan, label: &str) {
        self.update(|view, _, cx| view.start_refactor(plan, Origin::new(label), cx));
        self.until("refactor did not finish", |work| {
            !work.read(|view, _| view.file_operation)
        });
    }

    pub(crate) fn command(&mut self) {
        self.until("language server did not acknowledge the document", |work| {
            work.read(|view, _| {
                let doc = view.documents.active().unwrap();
                view.language_server_ready()
                    && view.lsp_versions.iter().any(|((_, key), (local, _))| {
                        doc.key() == Some(key) && *local == doc.version
                    })
            })
        });
        self.update(|view, _, cx| {
            let doc = view.documents.active().unwrap();
            let target = crate::state::intention_bulb::Target {
                epoch: view.lsp_epoch,
                generation: view.lsp_status.connection.as_ref().unwrap().generation,
                document: doc.id,
                version: doc.version,
                key: doc.key().unwrap().clone(),
                selection: *doc.selections.selections.first().unwrap(),
            };
            let version = std::rc::Rc::new(view.refactor_sources().versions());
            let title = "Fix all".to_string();
            view.start_intention_delivery(
                target,
                version,
                title.clone(),
                Query::Deliver {
                    action: Action {
                        command: Some(tempest_lsp::command::Command {
                            title: title.clone(),
                            command: COMMAND.into(),
                            arguments: None,
                        }),
                        title,
                        kind: Some("quickfix".into()),
                        preferred: false,
                        edit: None,
                        raw: Arc::new(json!({})),
                    },
                    purpose: Purpose::Apply,
                },
                None,
                cx,
            );
        });
    }

    pub(crate) fn apply_response(&mut self, fixture: &Fixture) -> Value {
        let mut response = None;
        self.until("the fake server did not receive an apply reply", |_| {
            response = fixture
                .messages()
                .into_iter()
                .find(|frame| frame["id"] == "apply");
            response.is_some()
        });
        response.unwrap()["result"].clone()
    }
}

pub(crate) fn with_server(
    cx: &mut TestAppContext,
    script: &str,
    test: impl FnOnce(&mut Workbench, &Fixture),
) {
    with_server_capabilities(
        cx,
        script,
        "executeCommandProvider=dict(commands=['_typescript.applyFixAllCodeAction'])",
        test,
    );
}

pub(crate) fn with_server_capabilities(
    cx: &mut TestAppContext,
    script: &str,
    capabilities: &str,
    test: impl FnOnce(&mut Workbench, &Fixture),
) {
    cx.executor().allow_parking();
    let fixture = Fixture::new(false);
    let source = fs::read_to_string(&fixture.server)
        .unwrap()
        .replace(
            "result=dict(capabilities={})",
            &format!("result=dict(capabilities=dict({capabilities}))"),
        )
        .replace(
            "    if method == 'shutdown':",
            &format!("{script}\n    if method == 'shutdown':"),
        );
    fs::write(&fixture.server, source).unwrap();
    fs::write(fixture.log.with_extension("jsonl.crashed"), "").unwrap();
    let mut work = Workbench::new(&fixture.root, cx);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        work.update(|view, _, cx| {
            view.lsp_environment = fixture.environment.clone();
            view.begin_folder_trust(fixture.temp.path().join("trust"), cx);
        });
        work.until("folder trust prompt did not appear", |work| {
            work.read(|view, _| view.trust_dialog_visible())
        });
        work.update(|view, _, cx| view.answer_folder_trust(true, cx));
        test(&mut work, &fixture);
    }));
    if let Some(session) = work.update(|view, _, _| view.take_language_server_for_shutdown()) {
        runtime().block_on(session.shutdown());
    }
    let pids = fixture.pids();
    assert_process_groups_stopped(&pids);
    if let Err(failure) = result {
        std::panic::resume_unwind(failure);
    }
    assert!(!pids.is_empty(), "the fixture did not start a server");
}

pub(crate) fn held_script() -> &'static str {
    r#"
    if method == 'workspace/executeCommand':
        execute = message['id']
        with open(log + '.edit') as edit:
            send(dict(id='apply', method='workspace/applyEdit',
                      params=dict(label='Fix all', edit=json.load(edit))))
    if message.get('id') == 'apply' and method is None:
        send(dict(id=execute, result=None))
"#
}

pub(crate) fn edit_file(path: &Path, end: u32, new_text: &str, annotation: Option<&str>) -> Value {
    let mut edit = json!({
        "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": end}},
        "newText": new_text
    });
    if let Some(annotation) = annotation {
        edit["annotationId"] = json!(annotation);
    }
    json!({"textDocument": {"uri": uri(path), "version": null}, "edits": [edit]})
}

pub(crate) fn uri(path: &Path) -> String {
    if path.exists() {
        path_to_uri(path).unwrap()
    } else {
        format!(
            "{}/{}",
            path_to_uri(path.parent().unwrap()).unwrap(),
            path.file_name().unwrap().to_str().unwrap()
        )
    }
}

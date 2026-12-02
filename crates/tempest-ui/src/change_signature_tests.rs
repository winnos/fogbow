use gpui::{EntityInputHandler, TestAppContext};

use crate::{
    owned_popup::Owned,
    refactor_test_support::Workbench,
    state::change_signature::{Cell, Form},
};

#[gpui::test]
fn form_switches_between_two_native_input_cells(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    work.update(|view, window, cx| {
        view.show_change_signature(
            None,
            Form {
                name: String::new(),
                return_type: "number".into(),
                original_return_type: "number".into(),
                focus: Cell::Name,
                rows: Vec::new(),
                typescript: true,
                kind: tempest_syntax::call_sites::Kind::Function,
            },
            window,
            cx,
        );
    });
    work.settle();
    work.mark("tiếng");
    assert!(work.bounds("change-signature-dialog").is_some());
    work.update(|view, window, cx| {
        let bounds = view
            .input
            .line_bounds
            .expect("focused cell paints its input");
        assert!(view.bounds_for_range(0..5, bounds, window, cx).is_some());
    });
    work.keys("tab");
    work.read(|view, _| {
        assert!(view.input_composition().is_some());
        assert_eq!(view.line_input.as_ref().unwrap().text(), "tiếng");
        assert_eq!(
            view.refactor_gen.signature.as_ref().unwrap().form.focus,
            Cell::Name
        );
    });
    work.keys("enter tab");
    work.read(|view, _| {
        assert_eq!(view.owned_popup(), Some(&Owned::ChangeSignature));
        assert!(view.input_composition().is_none());
        let form = &view.refactor_gen.signature.as_ref().unwrap().form;
        assert_eq!(form.focus, Cell::ReturnType);
        assert_eq!(form.name, "tiếng");
        assert_eq!(view.line_input.as_ref().unwrap().text(), "number");
    });
    work.mark("kiểu");
    work.keys("escape");
    work.read(|view, _| {
        assert_eq!(view.owned_popup(), Some(&Owned::ChangeSignature));
        assert!(view.input_composition().is_none());
        assert_eq!(view.line_input.as_ref().unwrap().text(), "number");
    });
    work.keys("shift-tab");
    work.read(|view, _| assert_eq!(view.line_input.as_ref().unwrap().text(), "tiếng"));
}

#[gpui::test]
fn form_opens_the_current_signature_and_keeps_cells_across_backdrop_dismissal(
    cx: &mut TestAppContext,
) {
    use crate::refactor_test_support::with_server_capabilities;
    use crate::state::{actions::ActionId, change_signature::Column};

    let source = "export function total(price: number, tax = 1): number { return price + tax; }";
    with_server_capabilities(cx, "", "codeActionProvider=True", |work, _| {
        let path = work.write("pricing.ts", source);
        work.open(&path);
        work.update(|view, _, cx| {
            view.select_at(source.find("total").unwrap(), false, false, cx);
        });
        work.until("Change Signature must be enabled", |work| {
            work.read(|view, _| {
                ActionId::ChangeSignature
                    .spec()
                    .enabled(&view.action_context(), true)
            })
        });
        work.keys("cmd-f6");
        work.until("Change Signature did not open", |work| {
            work.read(|view, _| view.owned_popup() == Some(&Owned::ChangeSignature))
        });
        work.read(|view, _| {
            let form = &view.refactor_gen.signature.as_ref().unwrap().form;
            assert_eq!(form.preview_line(), "total(price: number, tax = 1): number");
        });
        work.keys("tab tab");
        work.mark("giá");
        work.keys("enter alt-down");
        work.read(|view, _| {
            let form = &view.refactor_gen.signature.as_ref().unwrap().form;
            assert_eq!(form.focus, Cell::Param(1, Column::Name));
            assert_eq!(form.rows[1].name, "pricegiá");
            assert!(form.warning().is_some());
        });
        let panel = work.bounds("change-signature-dialog").unwrap();
        crate::git_gutter_tests::click(
            &mut work.visual,
            gpui::point(panel.left() / 2., panel.top() / 2.),
        );
        work.settle();
        assert!(work.read(|view, _| view.owned_popup().is_none()));
        work.keys("cmd-f6");
        work.until("Change Signature did not reopen", |work| {
            work.read(|view, _| view.owned_popup() == Some(&Owned::ChangeSignature))
        });
        work.read(|view, _| {
            let form = &view.refactor_gen.signature.as_ref().unwrap().form;
            assert_eq!(form.rows[1].name, "pricegiá");
        });
    });
}

const FUNCTION: &str =
    "export function total(price: number, tax: number): number { return price + tax; }\n";

#[gpui::test]
fn form_each_column_uses_native_composition_and_parameter_buttons(cx: &mut TestAppContext) {
    use crate::{refactor_test_support::with_server_capabilities, state::change_signature::Column};

    with_server_capabilities(cx, "", "codeActionProvider=True", |work, _| {
        let path = work.write("pricing.ts", FUNCTION);
        work.open(&path);
        open_form(work, FUNCTION.find("total").unwrap());
        for cell in [Cell::Name, Cell::ReturnType]
            .into_iter()
            .chain(Column::ALL.map(|column| Cell::Param(0, column)))
        {
            work.mark("tiếng");
            work.keys("tab");
            work.read(|view, _| {
                assert_eq!(
                    view.refactor_gen.signature.as_ref().unwrap().form.focus,
                    cell
                );
                assert!(view.input_composition().is_some());
                assert!(view.line_input.as_ref().unwrap().text().ends_with("tiếng"));
            });
            work.keys("escape");
            work.read(|view, _| {
                assert!(view.input_composition().is_none());
                assert_eq!(view.owned_popup(), Some(&Owned::ChangeSignature));
            });
            work.mark("việt");
            work.keys("enter");
            work.read(|view, _| {
                let form = &view.refactor_gen.signature.as_ref().unwrap().form;
                assert_eq!(form.focus, cell);
                assert!(form.text(cell).ends_with("việt"));
            });
            work.keys("tab");
        }
        work.click("change-signature-Add");
        work.read(|view, _| {
            assert_eq!(
                view.refactor_gen
                    .signature
                    .as_ref()
                    .unwrap()
                    .form
                    .rows
                    .len(),
                3
            )
        });
        work.click("change-signature-Remove");
        work.read(|view, _| {
            assert_eq!(
                view.refactor_gen
                    .signature
                    .as_ref()
                    .unwrap()
                    .form
                    .rows
                    .len(),
                2
            )
        });
        work.keys("escape");
        assert!(work.read(|view, _| view.owned_popup().is_none()));
    });
}

fn open_form(work: &mut Workbench, byte: usize) {
    work.update(|view, _, cx| view.select_at(byte, false, false, cx));
    work.until("Change Signature must be enabled", |work| {
        work.read(|view, _| {
            crate::state::actions::ActionId::ChangeSignature
                .spec()
                .enabled(&view.action_context(), true)
        })
    });
    work.keys("cmd-f6");
    work.until("The Change Signature form did not open", |work| {
        work.read(|view, _| view.owned_popup() == Some(&Owned::ChangeSignature))
    });
}

#[gpui::test]
fn call_site_entry_opens_the_unopened_declaration_and_shows_nonblocking_conflicts(
    cx: &mut TestAppContext,
) {
    use crate::{refactor_test_support::with_server_capabilities, state::refactor::Row};

    const SCRIPT: &str = r#"
    if method == 'textDocument/definition':
        uri = message['params']['textDocument']['uri'].rsplit('/', 1)[0] + '/pricing.ts'
        send(dict(id=message['id'], result=[dict(uri=uri, range=dict(
            start=dict(line=0, character=16), end=dict(line=0, character=21)))]))
    if method == 'workspace/executeCommand':
        file = message['params']['arguments'][1]['file'].rsplit('/', 1)[0] + '/caller.ts'
        refs = [dict(file=file, start=dict(line=line, offset=at), end=dict(line=line, offset=at+5))
            for line, at in [(1, 10), (2, 21), (3, 23)]]
        send(dict(id=message['id'], result=dict(type='response', success=True, body=dict(refs=refs))))
"#;
    with_server_capabilities(
        cx,
        SCRIPT,
        "codeActionProvider=True, definitionProvider=True, referencesProvider=True, executeCommandProvider=dict(commands=['typescript.tsserverRequest'])",
        |work, fixture| {
            work.write("pricing.ts", FUNCTION);
            let caller = "import { total } from './pricing';\nexport const safe = total(2, 3);\nexport const unsafe = total(...tuple);\n";
            let path = work.write("caller.ts", caller);
            work.until("Folder trust did not persist", |work| {
                work.read(|view, _| view.server_trust() == Some(true))
            });
            let alias = tempfile::tempdir().unwrap();
            let parent = alias.path().join("parent");
            std::os::unix::fs::symlink(work.root.parent().unwrap(), &parent).unwrap();
            let link = parent.join(work.root.file_name().unwrap());
            work.update(|view, _, cx| view.open_project(link.clone(), cx));
            work.open(&path);
            assert!(work.read(|view, _| view.project_root.as_deref() == Some(link.as_path())));
            open_form(work, caller.find("total(2").unwrap());
            assert!(work.read(|view, _| view.documents.tabs.len() == 1));
            work.keys("tab tab alt-down enter");
            work.until("Change Signature did not open the preview", |work| {
                work.read(|view, _| view.refactor.preview.is_some())
            });
            work.read(|view, _| {
                let preview = view.refactor.preview.as_ref().unwrap().test_model();
                let conflicts: Vec<_> = preview
                    .rows()
                    .iter()
                    .filter_map(|&row| match row {
                        Row::Conflict(index) => preview.conflict(index),
                        _ => None,
                    })
                    .collect();
                assert_eq!(conflicts.len(), 1);
                assert!(!conflicts[0].blocking);
                assert!(conflicts[0].reason.contains("spread"));
                assert_eq!(
                    crate::refactor_preview::test_display_path(view, &conflicts[0].path),
                    "caller.ts"
                );
                let files = preview.plan().files;
                assert_eq!(
                    files
                        .iter()
                        .map(|file| crate::refactor_preview::test_display_path(
                            view,
                            file.key.path()
                        ))
                        .collect::<Vec<_>>(),
                    ["caller.ts", "pricing.ts"]
                );
                assert!(view.refactor.preview.as_ref().unwrap().can_apply());
            });
            assert!(fixture.messages().iter().any(|message| {
                message["method"] == "workspace/executeCommand"
                    && message["params"]["arguments"][0] == "references"
                    && message["params"]["arguments"][1]["file"]
                        .as_str()
                        .unwrap()
                        .ends_with("/pricing.ts")
            }));
        },
    );
}

#[gpui::test]
fn a_capped_reference_answer_refuses_to_open_a_preview(cx: &mut TestAppContext) {
    use crate::{refactor_test_support::with_server_capabilities, state::change_signature::CAPPED};

    const SCRIPT: &str = r#"
    if method == 'textDocument/references':
        uri = message['params']['textDocument']['uri']
        send(dict(id=message['id'], result=[dict(uri=uri, range=dict(
            start=dict(line=n, character=0), end=dict(line=n, character=1)))
            for n in range(20001)]))
"#;
    with_server_capabilities(
        cx,
        SCRIPT,
        "codeActionProvider=True, referencesProvider=True",
        |work, _| {
            let path = work.write("pricing.ts", FUNCTION);
            work.open(&path);
            open_form(work, FUNCTION.find("total").unwrap());
            work.keys("tab tab alt-down enter");
            work.until("A capped answer must produce a refusal", |work| {
                work.read(|view, _| view.dialog.is_some())
            });
            work.read(|view, _| {
                assert_eq!(view.dialog.as_ref().unwrap().body, CAPPED);
                assert!(view.refactor.preview.is_none());
            });
        },
    );
}

const PREVIEW_SOURCE: &str = "export function work(a: number, b: number) {}\n";
const PREVIEW_CALLER: &str = "import { work } from './pricing';\nwork(1, 2);\n";

fn with_signature_preview_server(
    cx: &mut TestAppContext,
    exercise: impl FnOnce(&mut Workbench, u64),
) {
    use crate::refactor_test_support::with_server_capabilities;

    const SCRIPT: &str = r#"
    if method == 'textDocument/references':
        params = message['params']
        uri = params['textDocument']['uri'].rsplit('/', 1)[0] + '/caller.ts'
        refs = [] if params['position']['character'] != 16 else [dict(uri=uri, range=dict(
            start=dict(line=1, character=0), end=dict(line=1, character=4)))]
        send(dict(id=message['id'], result=refs))
"#;
    with_server_capabilities(
        cx,
        SCRIPT,
        "codeActionProvider=True, referencesProvider=True",
        |work, _| {
            work.write("tsconfig.json", "{}");
            let path = work.write("pricing.ts", PREVIEW_SOURCE);
            work.write("caller.ts", PREVIEW_CALLER);
            let id = work.open(&path);
            work.until(
                "The references server did not acknowledge the document",
                |work| {
                    work.read(|view, _| {
                        view.language_server_ready() && view.lsp_attached.contains_key(&id)
                    })
                },
            );
            exercise(work, id);
        },
    );
}

fn assert_signature_preview_keeps_caller_selected(work: &mut Workbench) {
    use crate::state::refactor::Row;

    work.until("The signature edit did not open a preview", |work| {
        work.read(|view, _| view.refactor.preview.is_some())
    });
    let caller = work.read(|view, _| {
        let model = view.refactor.preview.as_ref().unwrap().test_model();
        assert_eq!(model.plan().files.len(), 2);
        model.rows().iter().copied().find(|row| {
            matches!(row, Row::File(file) if model.file(*file).unwrap().key.path().ends_with("caller.ts"))
        }).unwrap()
    });
    work.update(|view, _, _| {
        view.refactor.preview.as_mut().unwrap().toggle_row(caller);
    });
    work.read(|view, _| {
        let preview = view.refactor.preview.as_ref().unwrap();
        assert_eq!(preview.test_model().included(caller), Some(true));
        assert_eq!(preview.test_model().plan().files.len(), 2);
        assert!(preview.can_apply());
    });
}

#[gpui::test]
fn change_signature_preview_cannot_exclude_a_caller(cx: &mut TestAppContext) {
    with_signature_preview_server(cx, |work, _| {
        open_form(work, PREVIEW_SOURCE.find("work").unwrap());
        work.keys("tab tab alt-down enter");
        assert_signature_preview_keeps_caller_selected(work);
    });
}

#[gpui::test]
fn safe_delete_parameter_opens_a_preview_that_cannot_exclude_a_caller(cx: &mut TestAppContext) {
    with_signature_preview_server(cx, |work, id| {
        work.update(|view, _, cx| {
            view.select_at(PREVIEW_SOURCE.find("a:").unwrap(), false, false, cx);
        });
        work.keys("cmd-delete");
        work.until("Safe Delete did not finish checking references", |work| {
            work.read(|view, _| view.refactor.preview.is_some()) || work.text(id) != PREVIEW_SOURCE
        });
        assert_eq!(
            work.text(id),
            PREVIEW_SOURCE,
            "Safe Delete applied before preview"
        );
        assert_signature_preview_keeps_caller_selected(work);
    });
}

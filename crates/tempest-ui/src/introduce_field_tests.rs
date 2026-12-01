use gpui::TestAppContext;

use crate::{
    intentions::PreviewState,
    owned_popup::Owned,
    refactor_test_support::{Workbench, with_server_capabilities},
    state::{
        actions::ActionId,
        documents::DocumentId,
        introduce_field::{Init, Occurrences, Visibility},
        lsp::tests::Fixture,
    },
};

const SOURCE: &str =
    "export class Account {\n    used = 0;\n    total() { return 6 * 7 + (6 * 7); }\n}\n";
const SCRIPT: &str = r#"
    if method == 'textDocument/codeAction':
        send(dict(id=message['id'], result=[]))
    if method == 'textDocument/hover':
        send(dict(id=message['id'], result=dict(contents=dict(
            kind='markdown', value='```typescript\n(property) Account.base: number\n```'))))
"#;

fn with_document(
    cx: &mut TestAppContext,
    source: &str,
    test: impl FnOnce(&mut Workbench, &Fixture, DocumentId),
) {
    with_server_capabilities(
        cx,
        SCRIPT,
        "codeActionProvider=True, hoverProvider=True",
        |work, fixture| {
            let path = work.write("account.ts", source);
            let id = work.open(&path);
            work.until(
                "Introduce Field must be available in the script editor",
                |work| {
                    work.read(|view, _| {
                        ActionId::IntroduceField
                            .spec()
                            .enabled(&view.action_context(), true)
                            && view.lsp_versions.keys().any(|(_, key)| key.path() == path)
                    })
                },
            );
            test(work, fixture, id);
        },
    );
}

fn select(work: &mut Workbench, source: &str, expression: &str) -> usize {
    let start = source.find(expression).unwrap();
    work.update(|view, _, cx| {
        view.select_at(start, false, false, cx);
        view.select_at(start + expression.len(), true, false, cx);
    });
    work.settle();
    start + expression.len()
}

#[gpui::test]
fn introduce_field_options_use_the_owned_list_keys(cx: &mut TestAppContext) {
    with_document(cx, SOURCE, |work, _, id| {
        select(work, SOURCE, "6 * 7");
        work.keys("ctrl-alt-f");
        assert!(work.bounds("introduce-field-options").is_some());
        work.keys("a");
        work.read(|view, _| {
            assert!(view.line_input.is_none());
            let state = &view.popup.as_ref().unwrap().state;
            assert_eq!(state.query(), "");
            assert_eq!(state.selected, Some(0));
            assert_eq!(state.items[0].text, "Replace · This occurrence");
        });
        work.keys("space down right down right left right down space");
        work.read(|view, _| {
            let session = view.refactor_gen.introduce_field.as_ref().unwrap();
            assert_eq!(session.options.occurrences, Occurrences::All(2));
            assert_eq!(session.options.init, Init::Constructor);
            assert_eq!(session.options.visibility, Visibility::Protected);
            assert!(session.options.readonly);
        });
        work.keys("enter");
        work.until("constructor extraction did not apply", |work| {
            work.text(id).contains("protected readonly value;")
                && !work.read(|view, _| view.file_operation)
        });
        let text = work.text(id);
        assert!(text.contains("constructor() {\n        this.value = 6 * 7;\n"));
        assert!(text.contains("return this.value + (this.value);"));
        assert_eq!(text.matches("6 * 7").count(), 1);
    });
}

#[gpui::test]
fn introduce_field_can_open_from_the_local_refactor_row_during_a_preview(cx: &mut TestAppContext) {
    with_document(cx, SOURCE, |work, fixture, id| {
        select(work, SOURCE, "6 * 7");
        work.keys("ctrl-t");
        work.until("Refactor This did not receive its rows", |work| {
            work.read(|view, _| {
                view.intentions
                    .as_ref()
                    .is_some_and(|popup| popup.numbered())
            })
        });
        work.keys("i n t r o d u c e");
        work.update(|view, _, _| view.intentions.as_mut().unwrap().preview = PreviewState::Loading);
        work.keys("enter");
        work.visual
            .update(|window, cx| window.simulate_next_frame(cx));
        work.until("local row did not open the Introduce Field popup", |work| {
            work.read(|view, _| view.owned_popup() == Some(&Owned::IntroduceField))
        });
        assert!(!work.read(|view, _| view.rename.holds(id)));
        assert!(
            fixture
                .messages()
                .iter()
                .all(|message| message["method"] != "textDocument/prepareRename")
        );
        work.keys("escape");
        assert!(work.read(|view, _| view.owned_popup().is_none()));
        assert_eq!(work.text(id), SOURCE);
    });
}

#[gpui::test]
fn introduce_field_enables_current_method_from_type_information(cx: &mut TestAppContext) {
    let source = "export class Account {\n    base = 1;\n    total() {\n        return this.base;\n    }\n}\n";
    with_document(cx, source, |work, _, id| {
        select(work, source, "this.base");
        work.keys("ctrl-alt-f");
        work.until("quick-info did not enable Current method", |work| {
            work.read(|view, _| {
                view.popup.as_ref().is_some_and(|popup| {
                    !popup
                        .state
                        .items
                        .iter()
                        .any(|item| item.text.contains("Type cannot be inferred"))
                })
            })
        });
        work.keys("down left enter");
        work.until("method extraction did not apply", |work| {
            work.text(id).contains("private base2!: number;")
        });
        assert!(
            work.text(id)
                .contains("this.base2 = this.base;\n        return this.base2;")
        );
    });
}

#[gpui::test]
fn introduce_field_refuses_an_expression_outside_a_class(cx: &mut TestAppContext) {
    let source = "export const total = 6 * 7;\n";
    with_document(cx, source, |work, _, id| {
        select(work, source, "6 * 7");
        work.keys("ctrl-alt-f");
        assert!(work.bounds("dialog-body").is_some());
        assert!(work.read(|view, _| view.owned_popup().is_none()));
        assert_eq!(work.text(id), source);
    });
}

#[gpui::test]
fn introduce_field_flips_above_a_caret_near_the_bottom(cx: &mut TestAppContext) {
    use crate::theme_adapter::length;

    let source = format!("{}{SOURCE}", "// account\n".repeat(60));
    with_document(cx, &source, |work, _, _| {
        work.visual
            .simulate_resize(gpui::size(length(850.), length(570.)));
        let byte = select(work, &source, "6 * 7");
        work.keys("ctrl-alt-f");
        let panel = work.bounds("introduce-field-options").unwrap();
        let (anchor, area) =
            work.update(|view, window, cx| view.caret_anchor_rect(byte, window, cx).unwrap());
        assert!(anchor.y + anchor.height > area.y + area.height - f32::from(panel.size.height));
        assert!(
            f32::from(panel.bottom()) <= anchor.y,
            "{panel:?}, {anchor:?}"
        );
    });
}

use gpui::{EntityInputHandler, TestAppContext};

use crate::{
    owned_popup::Owned,
    react_refactor::Field,
    refactor_test_support::{Workbench, with_server_capabilities},
    state::{actions::ActionId, react_refactor::Kind},
};

const SOURCE: &str =
    "export function View({ title }: { title: string }) { return <b>{title}</b>; }\n";
const JSX: &str = "<b>{title}</b>";

fn select(work: &mut Workbench, source: &str, selection: &str) {
    let start = source.find(selection).unwrap();
    work.update(|view, _, cx| {
        view.select_at(start, false, false, cx);
        view.select_at(start + selection.len(), true, false, cx);
    });
}

fn open_extract(work: &mut Workbench) {
    work.until("The script server is not ready", |work| {
        work.read(|view, _| view.intentions_target().is_some())
    });
    work.update(|view, window, cx| view.open_extract_component(window, cx));
    work.until("Extract Component did not open", |work| {
        work.read(|view, _| view.owned_popup() == Some(&Owned::ExtractComponent))
    });
}

#[gpui::test]
fn name_validation_and_native_composition_share_the_centered_form(cx: &mut TestAppContext) {
    with_server_capabilities(cx, "", "codeActionProvider=True", |work, _| {
        let path = work.write("view.tsx", SOURCE);
        work.open(&path);
        select(work, SOURCE, JSX);
        open_extract(work);
        work.keys("enter");
        assert!(work.bounds("extract-component-error").is_some());
        work.mark("tiếng");
        work.settle();
        assert!(work.bounds("extract-component-dialog").is_some());
        work.update(|view, window, cx| {
            let bounds = view
                .input
                .line_bounds
                .expect("native name field is painted");
            assert!(view.bounds_for_range(0..5, bounds, window, cx).is_some());
        });
        work.keys("tab");
        work.read(|view, _| {
            let session = view.refactor_gen.extract_component.as_ref().unwrap();
            assert_eq!(session.field, Field::Name);
            assert_eq!(session.kind, Kind::Functional);
            assert!(view.input_composition().is_some());
        });
        work.keys("escape");
        work.read(|view, _| {
            assert_eq!(view.owned_popup(), Some(&Owned::ExtractComponent));
            assert!(view.input_composition().is_none());
            assert!(view.line_input.as_ref().unwrap().text().is_empty());
        });
        work.mark("Tiếng");
        work.keys("enter");
        work.read(|view, _| {
            let session = view.refactor_gen.extract_component.as_ref().unwrap();
            assert_eq!(session.name, "Tiếng");
            assert!(session.extraction.validate_name(&session.name).is_ok());
            assert_eq!(view.owned_popup(), Some(&Owned::ExtractComponent));
            assert!(view.input_composition().is_none());
        });
        work.keys("tab right");
        work.read(|view, _| {
            assert_eq!(
                view.refactor_gen.extract_component.as_ref().unwrap().kind,
                Kind::Class
            )
        });
        work.keys("escape");
        assert!(work.read(|view, _| view.owned_popup().is_none()));
    });
}

#[gpui::test]
fn refactor_this_offers_extract_only_in_jsx_and_incomplete_selection_has_a_reason(
    cx: &mut TestAppContext,
) {
    with_server_capabilities(cx, "", "codeActionProvider=True", |work, _| {
        for (file, source, selection, offered) in [
            ("plain.ts", "function view() { return 1; }", "1", false),
            ("view.tsx", SOURCE, "<b>{title", true),
        ] {
            let path = work.write(file, source);
            work.open(&path);
            select(work, source, selection);
            work.until("Refactor This is unavailable", |work| {
                work.read(|view, _| view.intentions_target().is_some())
            });
            work.keys("ctrl-t");
            work.until("Refactor This did not open", |work| {
                work.read(|view, _| view.intentions.is_some())
            });
            work.read(|view, _| {
                let popup = view.intentions.as_ref().unwrap();
                assert_eq!(
                    popup.list.local.contains(&ActionId::ExtractComponent),
                    offered
                );
            });
            work.keys("escape");
        }
        work.update(|view, window, cx| view.open_extract_component(window, cx));
        work.until("Incomplete JSX did not display a refusal", |work| {
            work.read(|view, _| {
                view.dialog.as_ref().is_some_and(|dialog| {
                    dialog.title == "Extract Component" && dialog.body.contains("complete JSX")
                })
            })
        });
    });
}

#[gpui::test]
fn accepting_from_refactor_this_opens_preview_before_the_one_step_edit(cx: &mut TestAppContext) {
    const SERVER: &str = r#"
    if method == 'textDocument/hover':
        send(dict(id=message['id'], result=dict(contents=dict(kind='markdown',
            value='```typescript\n(parameter) title: string\n```'))))
"#;
    with_server_capabilities(
        cx,
        SERVER,
        "codeActionProvider=True, hoverProvider=True",
        |work, _| {
            let path = work.write("view.tsx", SOURCE);
            let id = work.open(&path);
            select(work, SOURCE, JSX);
            work.until("Refactor This is unavailable", |work| {
                work.read(|view, _| view.intentions_target().is_some())
            });
            work.keys("ctrl-t");
            work.until("Extract Component row did not load", |work| {
                work.read(|view, _| {
                    view.intentions
                        .as_ref()
                        .is_some_and(|popup| popup.list.loaded)
                })
            });
            work.keys("e x t r a c t");
            work.read(|view, _| {
                assert_eq!(
                    view.intentions
                        .as_ref()
                        .unwrap()
                        .list
                        .selected()
                        .unwrap()
                        .local,
                    Some(ActionId::ExtractComponent)
                );
            });
            work.keys("enter");
            work.visual
                .update(|window, cx| window.simulate_next_frame(cx));
            work.until("The row did not open Extract Component", |work| {
                work.read(|view, _| view.owned_popup() == Some(&Owned::ExtractComponent))
            });
            work.mark("TitleLabel");
            work.keys("enter enter");
            work.until("Extract Component did not open Refactor Preview", |work| {
                work.read(|view, _| view.refactor.preview.is_some())
            });
            assert_eq!(work.text(id), SOURCE);
            work.read(|view, _| {
                let preview = view.refactor.preview.as_ref().unwrap();
                assert!(preview.can_apply());
                let model = preview.test_model();
                let plan = model.plan();
                assert_eq!(plan.files.len(), 1);
                assert!(
                    plan.files[0]
                        .changes
                        .iter()
                        .any(|change| change.text().contains("title: string"))
                );
            });
            work.keys("cmd-enter");
            work.until("Apply did not change the source", |work| {
                work.text(id).contains("<TitleLabel title={title} />")
            });
            work.keys("cmd-z");
            work.until("Undo did not restore the source", |work| {
                work.text(id) == SOURCE
            });
        },
    );
}
